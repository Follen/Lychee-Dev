mod auth;
use auth::{
    AuthLoginInput, AuthLogoutInput, AuthStatusInput, auth_login, auth_logout, auth_status,
};
use clap::Args;
use lychee_core::ExitCode;
use lychee_publish::{
    Outcome, Plan, PlanMode, PlatformId, PublishEngine, PublishError, PublishPlatform,
    PublishRequest, Run,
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
    session::{SessionStatus, SessionStore, StoredSession},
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
    /// Sign in by scanning a platform QR code and save the verified account locally.
    "auth-login" AuthLogin(AuthLoginInput) -> SessionStatus, true, auth_login,
        "--platform blackbox", "--platform modus --account 123 --qr-out login.png";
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
        if matches!(
            code,
            ExitCode::InvalidArgs | ExitCode::InvalidInputOrProtocol
        ) {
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
        5 => Some(CliError::new(
            ExitCode::ExternalOrBusinessFailure,
            "publishing operation rejected",
        )),
        _ => Some(CliError::new(
            ExitCode::Pending,
            "publishing operation awaits verified readback",
        )),
    }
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
    /// Account and authorization JSON, or set LYCHEEDEV_PUBLISH_CONFIG to its path.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Additional protected game root. Repeat for multiple roots.
    #[arg(long)]
    #[serde(default)]
    game_root: Vec<PathBuf>,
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
        account: String,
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
        author: String,
        endpoint: Option<String>,
        dd_root: Option<PathBuf>,
        cookie: Option<Credential<String>>,
    },
    Modus {
        account: String,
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

fn stored(
    store: &SessionStore,
    platform: PlatformId,
    account: &str,
) -> std::result::Result<StoredSession, PublishError> {
    store.load(platform, account)?.ok_or_else(missing_auth)
}

impl Config {
    fn for_plan(id: PlatformId) -> Self {
        let account = "1".to_owned();
        match id {
            PlatformId::Blackbox => Self::Blackbox {
                account,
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
                author: account,
                endpoint: None,
                dd_root: None,
                cookie: None,
            },
            PlatformId::Modus => Self::Modus {
                account,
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
    Execute(PublishRequest),
    Status(String),
    Delete(String),
}

enum JobOutput {
    Plan(Plan),
    Outcome(Outcome),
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
    match perform(config, input.journal, input.game_root, Job::Plan(request))? {
        JobOutput::Plan(mut plan) => {
            plan.backup_output = plan.backup_output.map(|path| clean_path(&path));
            Ok(plan)
        }
        JobOutput::Outcome(_) => Err(invalid_mode()),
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

fn outcome(input: JournalInput, job: Job) -> Result<Outcome> {
    let path = input
        .config
        .or_else(|| env::var_os("LYCHEEDEV_PUBLISH_CONFIG").map(PathBuf::from))
        .ok_or_else(|| {
            CliError::args("provide --config or set LYCHEEDEV_PUBLISH_CONFIG to its path")
        })?;
    match perform(read_config(&path)?, input.journal, input.game_root, job)? {
        JobOutput::Outcome(outcome) => Ok(outcome),
        JobOutput::Plan(_) => Err(invalid_mode()),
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
    roots: Vec<PathBuf>,
    job: Job,
) -> Result<JobOutput> {
    let journal = journal_path(journal, roots.clone())?;
    let journal = journal.as_path();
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
                let session = if planning {
                    None
                } else {
                    let (current, store) = match session {
                        Some(credential) => (credential.get()?, None),
                        None => {
                            let store = SessionStore::new(journal);
                            (stored(&store, PlatformId::Blackbox, &account)?, Some(store))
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
                        Some(renewed)
                    } else {
                        Some(current)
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
                    let platform = Dd::with_endpoint(&author, origin, PlanSigner)?;
                    return run_job(&platform, journal, &roots, job).await;
                }
                let (session, store) = match cookie {
                    Some(cookie) => (
                        StoredSession::Dd {
                            uid: author.clone(),
                            ntes_yd_sess: cookie.get()?,
                            token: None,
                            token_updated_at: None,
                            dd_root: dd_root.clone(),
                        },
                        None,
                    ),
                    None => {
                        let store = Arc::new(SessionStore::new(journal));
                        (stored(&store, PlatformId::Dd, &author)?, Some(store))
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
                let (device, token) = match token {
                    Some(token) => (device, Some(token)),
                    None if planning => (device, None),
                    None => {
                        let StoredSession::Modus {
                            token, device_id, ..
                        } = stored(&SessionStore::new(journal), PlatformId::Modus, &account)?
                        else {
                            return Err(CliError::protocol("expected ModUs session"));
                        };
                        (device.or(device_id), Some(Credential::Value(token)))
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
    let engine = PublishEngine::new(platform, journal, roots)?;
    match job {
        Job::Plan(request) => match engine.run(PlanMode::Plan, &request).await? {
            Run::Plan(plan) => Ok(JobOutput::Plan(plan)),
            Run::Execute(_) => Err(invalid_mode()),
        },
        Job::Execute(request) => match engine.run(PlanMode::Execute, &request).await? {
            Run::Execute(outcome) => Ok(JobOutput::Outcome(outcome)),
            Run::Plan(_) => Err(invalid_mode()),
        },
        Job::Status(id) => Ok(JobOutput::Outcome(engine.status(&id).await?)),
        Job::Delete(id) => Ok(JobOutput::Outcome(engine.delete(&id).await?)),
    }
}
