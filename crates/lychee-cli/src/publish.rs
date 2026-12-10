mod auth;
mod backup_pack;
use auth::{
    AuthListInput, AuthLoginInput, AuthLogoutInput, AuthStatusInput, auth_list, auth_login,
    auth_logout, auth_status,
};
use backup_pack::{BackupPackInput, BackupPackOutput, backup_pack, spec_schema};
use clap::{Args, ValueEnum};
use lychee_core::ExitCode;
use lychee_publish::{
    CatalogReport, Outcome, Plan, PlanMode, PlatformId, PreflightReport, PublishEngine,
    PublishError, PublishPlatform, PublishRequest, Resource, Run, SweepReport,
    platforms::{
        blackbox::{self, Blackbox, BlackboxAuthClient},
        curseforge::CurseForge,
        dd::{
            self, Dd, DdAuthClient, DdSigner, SignedRequest,
            nep::{DdSessionSigner, NepDllSigner},
        },
        modus::Modus,
        newbee::{NewBee, Options},
    },
    session::{SessionList, SessionStatus, SessionStore, StoredSession},
};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use url::Url;

use crate::{
    cache::clean_path,
    checked_output,
    error::{CliError, Result, read_json_detailed},
    run as block_on,
};

commands! {
    "publish", "plan --request release.json", PublishCommand, PublishAction;
    /// Validate and hash a local publish request without credentials, network or journal writes.
    "plan" Plan(PlanInput) -> Plan, false, plan,
        "--request release.json",
        "--request release.json --config auth.json",
        request_schemas;
    /// Run read-only online preflight checks without writing journal state or mutating remote resources.
    "preflight" Preflight(RunInput) -> PreflightReport, false, preflight => preflight_status,
        "--request release.json --config auth.json",
        "--request release.json --config auth.json --sessions sessions",
        request_schemas;
    /// Scan local DD backup components or pack a verified ZIP for publish run.
    "backup-pack" BackupPack(BackupPackInput) -> BackupPackOutput, true, backup_pack,
        "--platform dd --product forever --scan-only",
        "--root _forever_ --all --output backup.zip",
        spec_schema;
    /// Query read-only platform catalogs (game versions, categories, and author-owned items) without journal writes.
    "catalog" Catalog(CatalogInput) -> CatalogReport, false, catalog,
        "--platform blackbox",
        "--platform modus --resource project",
        config_schemas;
    /// Execute a publish request using the configured account and a durable journal.
    "run" Run(RunInput) -> Outcome, true, run => outcome_status,
        "--request release.json --config auth.json",
        "--request release.json",
        request_schemas;
    /// Read back an original operation. Verified observations are recorded in its journal.
    "status" Status(OperationInput) -> Outcome, true, status => outcome_status,
        "--op-id release-1 --config auth.json",
        "--op-id release-1",
        config_schemas;
    /// Delete a verified remote resource after the platform's reference checks.
    "delete" Delete(OperationInput) -> Outcome, true, delete => outcome_status,
        "--op-id release-1 --config auth.json",
        "--op-id release-1",
        config_schemas;
    /// Scan and optionally delete orphan test resources matching a lychee-e2e- prefix.
    "sweep" Sweep(SweepInput) -> SweepReport, true, sweep => sweep_status,
        "--prefix lychee-e2e-run1 --config auth.json --dry-run",
        "--prefix lychee-e2e-run1 --config auth.json --sessions sessions",
        config_schemas;
    /// Sign in by scanning a platform QR code and save the verified account locally.
    "auth-login" AuthLogin(AuthLoginInput) -> SessionStatus, true, auth_login,
        "--platform blackbox", "--platform modus --account 123 --qr-out login.png";
    /// List saved local publishing sessions and their availability.
    "auth-list" AuthList(AuthListInput) -> SessionList, false, auth_list,
        "--platform dd", "--journal journal";
    /// Inspect the selected account's local session and expiration.
    "auth-status" AuthStatus(AuthStatusInput) -> SessionStatus, false, auth_status,
        "--platform dd --account 123", "--platform modus --account 123 --journal journal";
    /// Remove the selected account's local session and optionally log out of Blackbox.
    "auth-logout" AuthLogout(AuthLogoutInput) -> SessionStatus, true, auth_logout,
        "--platform modus --account 123", "--platform blackbox --account 123 --remote";
}

impl From<PublishError> for CliError {
    fn from(error: PublishError) -> Self {
        let code = match error {
            PublishError::Selection(_) => ExitCode::InvalidArgs,
            PublishError::Input(_) | PublishError::Protocol(_) => ExitCode::InvalidInputOrProtocol,
            PublishError::Capability(_) => ExitCode::CapabilityOrEnv,
            PublishError::Rejected(_) => ExitCode::ExternalOrBusinessFailure,
            PublishError::Pending(_) => ExitCode::Pending,
            PublishError::Journal(_) => ExitCode::Internal,
        };
        let mut cli_error = Self::new(code, error.to_string());
        if matches!(error, PublishError::Selection(_) | PublishError::Input(_)) {
            cli_error.hints.push(
                "Run lycheedev describe publish plan to inspect required request and platform metadata schemas."
                    .into(),
            );
        }
        if matches!(error, PublishError::Input(ref message) if (message.contains("ModUs ZIP is missing a .toc") || message.contains("ModUs ZIP .toc") && message.contains("## Interface:")))
        {
            cli_error.hints.push(
                "Ensure the ModUs ZIP archive contains <Addon>/<Addon>.toc with a numeric '## Interface:' line.".into(),
            );
        }
        cli_error
    }
}

fn outcome_status(outcome: &Outcome) -> Option<CliError> {
    match outcome.exit_code() {
        0 => None,
        5 => {
            let message = outcome
                .diagnostic
                .as_ref()
                .map_or_else(|| "publishing operation rejected".into(), |d| d.summary());
            Some(CliError::new(ExitCode::ExternalOrBusinessFailure, message))
        }
        _ => {
            let message = outcome.diagnostic.as_ref().map_or_else(
                || "publishing operation awaits verified readback".into(),
                |d| d.summary(),
            );
            Some(CliError::new(ExitCode::Pending, message))
        }
    }
}

fn preflight_status(report: &PreflightReport) -> Option<CliError> {
    if report.ok {
        return None;
    }
    let failed: Vec<_> = report
        .checks
        .iter()
        .filter(|check| !check.ok)
        .map(|check| format!("{}: {}", check.name, check.detail))
        .collect();
    let message = if failed.is_empty() {
        "publishing preflight failed".into()
    } else {
        failed.join("; ")
    };
    Some(CliError::new(ExitCode::ExternalOrBusinessFailure, message))
}

fn sweep_status(report: &SweepReport) -> Option<CliError> {
    if report.failed.is_empty() {
        return None;
    }
    Some(CliError::new(
        ExitCode::ExternalOrBusinessFailure,
        format!(
            "failed to delete {} matched test resource(s)",
            report.failed.len()
        ),
    ))
}

#[derive(Args, Deserialize, JsonSchema)]
struct PlanInput {
    /// PublishRequest JSON file.
    #[arg(long)]
    request: PathBuf,
    /// Optional configuration JSON for the account and endpoint.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Override the default state/publish journal directory. Planning leaves it untouched.
    #[arg(long)]
    journal: Option<PathBuf>,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

fn config_schemas() -> BTreeMap<&'static str, serde_json::Value> {
    BTreeMap::from([("config", schema_for!(Config).to_value())])
}

fn request_schemas() -> BTreeMap<&'static str, serde_json::Value> {
    let mut schemas = config_schemas();
    schemas.insert("request", schema_for!(PublishRequest).to_value());
    schemas
}

#[derive(Args, Deserialize, JsonSchema)]
struct JournalInput {
    /// Override the default state/publish journal directory.
    #[arg(long)]
    journal: Option<PathBuf>,
    /// Override the directory holding encrypted publishing sessions. Defaults to --journal.
    #[arg(long)]
    sessions: Option<PathBuf>,
    /// Account and authorization JSON, or set LYCHEEDEV_PUBLISH_CONFIG to its path.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "snake_case")]
enum CatalogPlatform {
    Curseforge,
    Blackbox,
    Dd,
    Newbee,
    Modus,
}

impl From<CatalogPlatform> for PlatformId {
    fn from(value: CatalogPlatform) -> Self {
        match value {
            CatalogPlatform::Curseforge => Self::Curseforge,
            CatalogPlatform::Blackbox => Self::Blackbox,
            CatalogPlatform::Dd => Self::Dd,
            CatalogPlatform::Newbee => Self::Newbee,
            CatalogPlatform::Modus => Self::Modus,
        }
    }
}

#[derive(Clone, Copy, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "snake_case")]
enum CatalogResource {
    Plugin,
    #[value(name = "weak_aura")]
    WeakAura,
    Backup,
    Project,
    Share,
}

impl From<CatalogResource> for Resource {
    fn from(value: CatalogResource) -> Self {
        match value {
            CatalogResource::Plugin => Self::Plugin,
            CatalogResource::WeakAura => Self::WeakAura,
            CatalogResource::Backup => Self::Backup,
            CatalogResource::Project => Self::Project,
            CatalogResource::Share => Self::Share,
        }
    }
}

#[derive(Args, Deserialize, JsonSchema)]
struct CatalogInput {
    /// Platform to query via its saved local session (alternative to --config).
    #[arg(long)]
    platform: Option<CatalogPlatform>,
    /// Account or author ID to select when multiple sessions are saved (required for --platform newbee/curseforge without --config).
    #[arg(long)]
    account: Option<String>,
    /// Optional resource scope (plugin, project, weak_aura, share, backup).
    #[arg(long)]
    resource: Option<CatalogResource>,
    /// Optional project ID, game type, or branch filter (for example 7, 200000081, or wowretail).
    #[arg(long)]
    project: Option<String>,
    /// Override the DD installation directory when using --platform dd.
    #[arg(long)]
    dd_root: Option<PathBuf>,
    /// Account and authorization JSON, or set LYCHEEDEV_PUBLISH_CONFIG to its path.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Override the directory holding encrypted publishing sessions. Defaults to --journal.
    #[arg(long)]
    sessions: Option<PathBuf>,
    /// Override the default state/publish directory (fallback for --sessions).
    #[arg(long)]
    journal: Option<PathBuf>,
}

#[derive(Args, Deserialize, JsonSchema)]
struct SweepInput {
    /// Required synthetic resource prefix starting with lychee-e2e-.
    #[arg(long)]
    prefix: String,
    /// List matched test resources without deleting them.
    #[arg(long)]
    #[serde(default)]
    dry_run: bool,
    #[command(flatten)]
    #[serde(flatten)]
    journal: JournalInput,
}

#[derive(Args, Deserialize, JsonSchema)]
struct RunInput {
    /// PublishRequest JSON file.
    #[arg(long)]
    request: PathBuf,
    #[command(flatten)]
    #[serde(flatten)]
    journal: JournalInput,
}

#[derive(Args, Deserialize, JsonSchema)]
struct OperationInput {
    /// Original operation ID recorded in the durable publishing journal.
    #[arg(long)]
    op_id: String,
    #[command(flatten)]
    #[serde(flatten)]
    journal: JournalInput,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "platform", rename_all = "snake_case", deny_unknown_fields)]
enum Config {
    Blackbox {
        #[serde(default)]
        account: Option<String>,
        endpoint: Option<String>,
        api_endpoint: Option<String>,
        session: Option<Credential<StoredSession>>,
    },
    Curseforge {
        account: String,
        core_endpoint: Option<String>,
        upload_endpoint: Option<String>,
        key: Option<Credential<String>>,
        token: Option<Credential<String>>,
    },
    Dd {
        #[serde(default)]
        author: Option<String>,
        endpoint: Option<String>,
        dd_root: Option<PathBuf>,
        cookie: Option<Credential<String>>,
    },
    Modus {
        #[serde(default)]
        account: Option<String>,
        endpoint: Option<String>,
        device: Option<String>,
        token: Option<Credential<String>>,
    },
    Newbee {
        account: String,
        cli_path: Option<PathBuf>,
        profile: Option<PathBuf>,
    },
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Credential<T> {
    Value(T),
    Env(String),
}

impl<T: DeserializeOwned> Credential<T> {
    fn get(&self) -> std::result::Result<T, PublishError>
    where
        T: Clone,
    {
        match self {
            Self::Value(value) => Ok(value.clone()),
            Self::Env(name) => {
                let value = env::var(name).map_err(|_| missing_auth())?;
                // A token environment variable contains raw text; structured authorization contains JSON.
                T::deserialize(serde_json::Value::String(value.clone()))
                    .or_else(|_| serde_json::from_str(&value))
                    .map_err(|_| {
                        PublishError::Input("invalid authorization environment value".into())
                    })
            }
        }
    }
}

fn missing_auth() -> PublishError {
    PublishError::Capability("explicit publishing authorization is required".into())
}

fn credential<T: Clone + DeserializeOwned>(
    value: &Option<Credential<T>>,
) -> std::result::Result<T, PublishError> {
    value.as_ref().ok_or_else(missing_auth)?.get()
}

struct PlanSigner;

impl DdSigner for PlanSigner {
    fn sign(&self, _: &Url, _: Option<&[u8]>) -> std::result::Result<SignedRequest, PublishError> {
        Err(missing_auth())
    }
}

fn resolve_stored_session(
    store: &SessionStore,
    platform: PlatformId,
    explicit: Option<&str>,
    read_only_sessions: bool,
) -> Result<(String, StoredSession)> {
    let list = if let Some(account) = explicit {
        if let Some(session) = store.load(platform, account)? {
            if !read_only_sessions {
                let _ = store.ensure_index(platform, account);
            }
            return Ok((account.to_owned(), session));
        }
        store.list(Some(platform)).ok()
    } else {
        Some(store.list(Some(platform))?)
    };
    let field = if platform == PlatformId::Dd {
        "author"
    } else {
        "account"
    };
    let mut error = CliError::from(missing_auth());
    if let Some(list) = list {
        let accounts: Vec<_> = list
            .sessions
            .iter()
            .filter(|s| s.authenticated)
            .map(|s| s.account.as_str())
            .collect();
        if explicit.is_none() {
            match accounts.as_slice() {
                [] => (),
                [account] if list.unindexed_count == 0 => {
                    if let Some(session) = store.load(platform, account)? {
                        return Ok(((*account).to_owned(), session));
                    }
                }
                _ => error = CliError::args("more than one local publishing session could match"),
            }
        }
        if !accounts.is_empty() {
            error = error.with_hint(format!(
                "Specify {field} in the config. Authenticated local {platform} accounts: {}.",
                accounts.join(", ")
            ));
        }
        if list.unindexed_count > 0 {
            error = error.with_hint(format!("Found {} unindexed legacy session(s). Specify the original {field} in the config or sign in again to index it.", list.unindexed_count));
        }
    }
    Err(error.with_hint(format!("Run lycheedev publish auth-list --platform {platform} to inspect local accounts or lycheedev publish auth-login --platform {platform} to sign in.")))
}

impl Config {
    fn for_plan(id: PlatformId) -> Self {
        let account = "1".to_owned();
        match id {
            PlatformId::Blackbox => Self::Blackbox {
                account: None,
                endpoint: None,
                api_endpoint: None,
                session: None,
            },
            PlatformId::Curseforge => Self::Curseforge {
                account,
                core_endpoint: None,
                upload_endpoint: None,
                key: None,
                token: None,
            },
            PlatformId::Dd => Self::Dd {
                author: None,
                endpoint: None,
                dd_root: None,
                cookie: None,
            },
            PlatformId::Modus => Self::Modus {
                account: None,
                endpoint: None,
                device: None,
                token: None,
            },
            PlatformId::Newbee => Self::Newbee {
                account,
                cli_path: None,
                profile: None,
            },
        }
    }
}

enum Job {
    Plan(PublishRequest),
    Preflight(PublishRequest),
    Catalog {
        resource: Option<Resource>,
        project: Option<String>,
    },
    Execute(PublishRequest),
    Status(String),
    Delete(String),
    Sweep {
        prefix: String,
        dry_run: bool,
    },
}

enum JobOutput {
    Plan(Plan),
    Preflight(PreflightReport),
    Catalog(CatalogReport),
    Outcome(Outcome),
    Sweep(SweepReport),
}

const REQUEST_SCHEMA_HINT: &str = "Run `lycheedev describe publish plan` to inspect the PublishRequest schema and per-platform metadata examples.";
const CONFIG_SCHEMA_HINT: &str =
    "Run `lycheedev describe publish run` to inspect the account config JSON schema.";

fn read_request(path: &Path) -> Result<PublishRequest> {
    read_json_detailed(path, "--request", false, Some(REQUEST_SCHEMA_HINT))
}

fn read_config(path: &Path) -> Result<Config> {
    read_json_detailed(path, "--config", true, Some(CONFIG_SCHEMA_HINT))
}

/// Deserialize only account and routing data for a plan. Credential slots retain their
/// names for config validation, while serde skips their contents.
struct PlanConfig(Config);

impl<'de> Deserialize<'de> for PlanConfig {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        use serde::de::{Error, IgnoredAny, MapAccess, Visitor};
        struct LocalFields;
        impl<'de> Visitor<'de> for LocalFields {
            type Value = PlanConfig;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a publishing configuration object")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<PlanConfig, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = match key.as_str() {
                        "cookie" | "token" | "session" | "key" => {
                            map.next_value::<IgnoredAny>()?;
                            serde_json::Value::Null
                        }
                        _ => map.next_value()?,
                    };
                    if fields.insert(key, value).is_some() {
                        return Err(A::Error::custom("duplicate configuration field"));
                    }
                }
                Config::deserialize(serde_json::Value::Object(fields))
                    .map(PlanConfig)
                    .map_err(A::Error::custom)
            }
        }
        deserializer.deserialize_map(LocalFields)
    }
}

fn plan(input: PlanInput) -> Result<Plan> {
    let request = read_request(&input.request)?;
    let config = input
        .config
        .as_deref()
        .map(|path| {
            read_json_detailed::<PlanConfig>(path, "--config", true, Some(CONFIG_SCHEMA_HINT))
        })
        .transpose()?
        .map(|local| local.0)
        .unwrap_or_else(|| Config::for_plan(request.platform));
    match perform(
        config,
        input.journal,
        None,
        input.game_root,
        Job::Plan(request),
    )? {
        JobOutput::Plan(mut plan) => {
            plan.backup_output = plan.backup_output.map(|path| clean_path(&path));
            Ok(plan)
        }
        _ => Err(invalid_mode()),
    }
}

fn preflight(input: RunInput) -> Result<PreflightReport> {
    let request = read_request(&input.request)?;
    let path = resolve_config_path(input.journal.config)?;
    match perform(
        read_config(&path)?,
        input.journal.journal,
        input.journal.sessions,
        input.journal.game_root,
        Job::Preflight(request),
    )? {
        JobOutput::Preflight(report) => Ok(report),
        _ => Err(invalid_mode()),
    }
}

fn catalog(input: CatalogInput) -> Result<CatalogReport> {
    let config = if let Some(platform) = input.platform {
        if input.config.is_some() {
            return Err(CliError::args(
                "specify either --platform or --config, not both",
            ));
        }
        let platform = PlatformId::from(platform);
        match platform {
            PlatformId::Blackbox => Config::Blackbox {
                account: input.account,
                endpoint: None,
                api_endpoint: None,
                session: None,
            },
            PlatformId::Dd => Config::Dd {
                author: input.account,
                endpoint: None,
                dd_root: input.dd_root,
                cookie: None,
            },
            PlatformId::Modus => Config::Modus {
                account: input.account,
                endpoint: None,
                device: None,
                token: None,
            },
            PlatformId::Newbee => Config::Newbee {
                account: input.account.ok_or_else(|| {
                    CliError::args("specify --account or --config for NewBee catalog")
                })?,
                cli_path: None,
                profile: None,
            },
            PlatformId::Curseforge => {
                return Err(CliError::args(
                    "CurseForge catalog requires --config with API credentials",
                ));
            }
        }
    } else {
        let path = resolve_config_path(input.config)?;
        read_config(&path)?
    };
    match perform(
        config,
        input.journal,
        input.sessions,
        vec![],
        Job::Catalog {
            resource: input.resource.map(Resource::from),
            project: input.project,
        },
    )? {
        JobOutput::Catalog(report) => Ok(report),
        _ => Err(invalid_mode()),
    }
}

fn sweep(input: SweepInput) -> Result<SweepReport> {
    let path = resolve_config_path(input.journal.config)?;
    match perform(
        read_config(&path)?,
        input.journal.journal,
        input.journal.sessions,
        input.journal.game_root,
        Job::Sweep {
            prefix: input.prefix,
            dry_run: input.dry_run,
        },
    )? {
        JobOutput::Sweep(report) => Ok(report),
        _ => Err(invalid_mode()),
    }
}

fn run(input: RunInput) -> Result<Outcome> {
    let request = read_request(&input.request)?;
    outcome(input.journal, Job::Execute(request))
}

fn status(input: OperationInput) -> Result<Outcome> {
    outcome(input.journal, Job::Status(input.op_id))
}

fn delete(input: OperationInput) -> Result<Outcome> {
    outcome(input.journal, Job::Delete(input.op_id))
}

fn resolve_config_path(config: Option<PathBuf>) -> Result<PathBuf> {
    config
        .or_else(|| env::var_os("LYCHEEDEV_PUBLISH_CONFIG").map(PathBuf::from))
        .ok_or_else(|| {
            CliError::args("provide --config or set LYCHEEDEV_PUBLISH_CONFIG to its path")
        })
}

fn outcome(input: JournalInput, job: Job) -> Result<Outcome> {
    let path = resolve_config_path(input.config)?;
    match perform(
        read_config(&path)?,
        input.journal,
        input.sessions,
        input.game_root,
        job,
    )? {
        JobOutput::Outcome(outcome) => Ok(outcome),
        _ => Err(invalid_mode()),
    }
}

fn invalid_mode() -> CliError {
    CliError::new(ExitCode::Internal, "publish engine returned the wrong mode")
}

fn journal_path(journal: Option<PathBuf>, roots: Vec<PathBuf>) -> Result<PathBuf> {
    let path = match journal {
        Some(path) => path,
        None => lychee_core::default_publish_journal_dir()?,
    };
    crate::cache::state_outside_cache(&checked_output(&path, roots)?)
}

fn perform(
    config: Config,
    journal: Option<PathBuf>,
    sessions: Option<PathBuf>,
    roots: Vec<PathBuf>,
    job: Job,
) -> Result<JobOutput> {
    let journal = journal_path(journal, roots.clone())?;
    let session_dir = match sessions {
        Some(path) => journal_path(Some(path), roots.clone())?,
        None => journal.clone(),
    };
    let journal = journal.as_path();
    let session_dir = session_dir.as_path();
    let read_only_sessions = session_dir != journal || matches!(&job, Job::Catalog { .. });
    if let Job::Plan(request) | Job::Execute(request) = &job
        && let Some(path) = &request.backup_output
    {
        checked_output(path, roots.clone())?;
    }
    let planning = matches!(&job, Job::Plan(_));
    block_on(async {
        match config {
            Config::Blackbox {
                account,
                endpoint,
                api_endpoint,
                session,
            } => {
                let origin = endpoint.as_deref().unwrap_or(blackbox::ORIGIN);
                let (account, session) = if planning {
                    (account.unwrap_or_else(|| "1".into()), None)
                } else {
                    let (account, current, store) = match session {
                        Some(credential) => (
                            account.ok_or_else(|| CliError::args("specify account in the config when supplying a Blackbox session"))?,
                            credential.get()?, None
                        ),
                        None => {
                            let store = SessionStore::new(session_dir);
                            let (account, session) = resolve_stored_session(
                                &store,
                                PlatformId::Blackbox,
                                account.as_deref(),
                                read_only_sessions,
                            )?;
                            (account, session, (!read_only_sessions).then_some(store))
                        }
                    };
                    if current.account_id() != account || current.platform() != PlatformId::Blackbox
                    {
                        return Err(CliError::args(
                            "Blackbox session differs from selected account",
                        ));
                    }
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(|_| PublishError::Capability("invalid session clock".into()))?
                        .as_secs();
                    if matches!(current, StoredSession::Blackbox { expire_at: Some(end), .. } if end <= now.saturating_add(300))
                    {
                        let client = BlackboxAuthClient::with_endpoint(
                            api_endpoint.as_deref().unwrap_or(blackbox::ACCOUNT),
                        )?;
                        let renewed = client.restore_session(&current).await?;
                        if let Some(store) = store {
                            store.renew(&account, &current, &renewed)?;
                        }
                        (account, Some(renewed))
                    } else {
                        (account, Some(current))
                    }
                };
                let platform = Blackbox::from_session_provider(&account, origin, move || {
                    session.clone().ok_or_else(missing_auth)
                })?;
                run_job(&platform, journal, &roots, job).await
            }
            Config::Curseforge {
                account,
                core_endpoint,
                upload_endpoint,
                key,
                token,
            } => {
                let key = move || credential(&key);
                let token = move || credential(&token);
                let platform = match (core_endpoint, upload_endpoint) {
                    (Some(core), Some(upload)) => {
                        CurseForge::with_endpoints(&account, &core, &upload, key, token)?
                    }
                    (None, None) => CurseForge::new(&account, key, token)?,
                    _ => {
                        return Err(CliError::args(
                            "configure both CurseForge endpoints together",
                        ));
                    }
                };
                run_job(&platform, journal, &roots, job).await
            }
            Config::Dd {
                author,
                endpoint,
                dd_root,
                cookie,
            } => {
                let origin = endpoint.as_deref().unwrap_or(dd::ORIGIN);
                if planning {
                    let platform =
                        Dd::with_endpoint(author.as_deref().unwrap_or("1"), origin, PlanSigner)?;
                    return run_job(&platform, journal, &roots, job).await;
                }
                let (author, session, store) = match cookie {
                    Some(cookie) => {
                        let author = author.ok_or_else(|| {
                            CliError::args(
                                "specify author in the config when supplying a DD cookie",
                            )
                        })?;
                        let parsed = dd::DdSessionCookie::parse_config_value(&cookie.get()?)?;
                        let session = StoredSession::Dd {
                            uid: author.clone(),
                            ntes_yd_sess: parsed.value,
                            cookie_name: parsed.name,
                            token: None,
                            token_updated_at: None,
                            dd_root: dd_root.clone(),
                        };
                        (author, session, None)
                    }
                    None => {
                        let store = Arc::new(SessionStore::new(session_dir));
                        let (author, session) = resolve_stored_session(
                            &store,
                            PlatformId::Dd,
                            author.as_deref(),
                            read_only_sessions,
                        )?;
                        (author, session, (!read_only_sessions).then_some(store))
                    }
                };
                let StoredSession::Dd {
                    dd_root: saved_root,
                    ..
                } = &session
                else {
                    return Err(CliError::protocol("expected DD session"));
                };
                let native = NepDllSigner::open(dd_root.as_deref().or(saved_root.as_deref()))?;
                let auth = DdAuthClient::with_endpoints(dd::QR_ORIGIN, origin)?;
                let signer = DdSessionSigner::open(auth, native, session, store).await?;
                let platform = Dd::with_endpoint(&author, origin, signer)?;
                run_job(&platform, journal, &roots, job).await
            }
            Config::Modus {
                account,
                endpoint,
                device,
                token,
            } => {
                let (account, device, token) = match token {
                    _ if planning => (account.unwrap_or_else(|| "1".into()), device, None),
                    Some(token) => (
                        account.ok_or_else(|| {
                            CliError::args(
                                "specify account in the config when supplying a ModUs token",
                            )
                        })?,
                        device,
                        Some(token),
                    ),
                    None => {
                        let (account, session) = resolve_stored_session(
                            &SessionStore::new(session_dir),
                            PlatformId::Modus,
                            account.as_deref(),
                            read_only_sessions,
                        )?;
                        let StoredSession::Modus {
                            token, device_id, ..
                        } = session
                        else {
                            return Err(CliError::protocol("expected ModUs session"));
                        };
                        (
                            account,
                            device.or(device_id),
                            Some(Credential::Value(token)),
                        )
                    }
                };
                let token = move || credential(&token);
                let platform = match endpoint {
                    Some(endpoint) => {
                        Modus::with_endpoint(&account, device.as_deref(), &endpoint, token)?
                    }
                    None => Modus::new(&account, device.as_deref(), token)?,
                };
                run_job(&platform, journal, &roots, job).await
            }
            Config::Newbee {
                account,
                cli_path,
                profile,
            } => {
                let platform = NewBee::new(&account, Options { cli_path, profile })?;
                run_job(&platform, journal, &roots, job).await
            }
        }
    })
}

async fn run_job(
    platform: &impl PublishPlatform,
    journal: &Path,
    roots: &[PathBuf],
    job: Job,
) -> Result<JobOutput> {
    if let Job::Catalog { resource, project } = job {
        return Ok(JobOutput::Catalog(
            platform.catalog(resource, project.as_deref()).await?,
        ));
    }
    let engine = PublishEngine::new(platform, journal, roots)?;
    match job {
        Job::Plan(request) => match engine.run(PlanMode::Plan, &request).await? {
            Run::Plan(plan) => Ok(JobOutput::Plan(plan)),
            Run::Execute(_) => Err(invalid_mode()),
        },
        Job::Preflight(request) => Ok(JobOutput::Preflight(
            engine.preflight_online(&request).await?,
        )),
        Job::Catalog { .. } => unreachable!("handled before opening publish journal"),
        Job::Execute(request) => match engine.run(PlanMode::Execute, &request).await? {
            Run::Execute(outcome) => Ok(JobOutput::Outcome(outcome)),
            Run::Plan(_) => Err(invalid_mode()),
        },
        Job::Status(id) => Ok(JobOutput::Outcome(engine.status(&id).await?)),
        Job::Delete(id) => Ok(JobOutput::Outcome(engine.delete(&id).await?)),
        Job::Sweep { prefix, dry_run } => Ok(JobOutput::Sweep(
            engine.sweep_orphans(&prefix, dry_run).await?,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_errors_do_not_attach_publish_plan_schema_hint() {
        let protocol_err = CliError::from(PublishError::Protocol(
            "DD QR confirmation omitted its session cookie".into(),
        ));
        assert_eq!(protocol_err.code, ExitCode::InvalidInputOrProtocol);
        assert!(
            protocol_err.hints.is_empty(),
            "unexpected hints on protocol error: {:?}",
            protocol_err.hints
        );

        let input_err = CliError::from(PublishError::Input("missing required metadata".into()));
        assert_eq!(input_err.code, ExitCode::InvalidInputOrProtocol);
        assert!(
            input_err
                .hints
                .iter()
                .any(|hint| hint.contains("describe publish plan")),
            "expected publish plan hint on input error: {:?}",
            input_err.hints
        );
    }
}
