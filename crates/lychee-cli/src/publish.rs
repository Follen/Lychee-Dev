use std::{
    collections::BTreeMap,
    env,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use clap::Args;
use lychee_core::ExitCode;
use lychee_publish::{
    Outcome, Plan, PlanMode, PlatformId, PublishEngine, PublishError, PublishPlatform,
    PublishRequest, Run,
    platforms::{
        blackbox::{Authorization, Blackbox},
        curseforge::CurseForge,
        dd::{Dd, DdSigner, SignedRequest},
        modus::Modus,
        newbee::{NewBee, Options},
    },
};
use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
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
        auth: Option<Credential<BlackboxAuth>>,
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
        signer: Option<Signer>,
        /// Deadline for one DD signer subprocess exchange, in milliseconds.
        #[serde(default = "signer_timeout_ms")]
        #[schemars(range(min = 1, max = 120000))]
        signer_timeout_ms: u64,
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

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct BlackboxAuth {
    cookie: String,
    #[serde(default)]
    query_by_route: BTreeMap<String, Vec<(String, String)>>,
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

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Signer {
    /// An explicit program reading {"url", "body"} from stdin and returning {"url", "headers"}.
    Executable(PathBuf),
}

#[derive(Serialize)]
struct SignerInput<'a> {
    url: &'a str,
    body: Option<&'a [u8]>,
}

#[derive(Deserialize)]
struct SignerOutput {
    url: String,
    headers: Vec<(String, String)>,
}

fn signer_timeout_ms() -> u64 {
    30_000
}

const SIGNER_OUTPUT_LIMIT: u64 = 64 * 1024;

struct DdAuthorization {
    signer: Option<Signer>,
    timeout: Duration,
}

impl DdSigner for DdAuthorization {
    fn sign(
        &self,
        url: &Url,
        body: Option<&[u8]>,
    ) -> std::result::Result<SignedRequest, PublishError> {
        let Some(Signer::Executable(program)) = &self.signer else {
            return Err(missing_auth());
        };
        if !program.is_absolute() || !program.is_file() {
            return Err(PublishError::Capability(
                "DD signer requires an existing absolute executable path".into(),
            ));
        }
        let request = serde_json::to_vec(&SignerInput {
            url: url.as_str(),
            body,
        })
        .map_err(|_| signer_error())?;
        let response = sign_with(Command::new(program), request, self.timeout)?;
        Ok(SignedRequest {
            url: response.url,
            headers: response.headers,
        })
    }
}

fn sign_with(
    mut command: Command,
    request: Vec<u8>,
    timeout: Duration,
) -> std::result::Result<SignerOutput, PublishError> {
    let deadline = Instant::now() + timeout;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| PublishError::Capability("DD signer could not start".into()))?;
    let result = exchange(&mut child, request, deadline);
    // Close the signer's pipes if either side exceeded the deadline or failed.
    if result.is_err() && child.kill().is_ok() {
        let _ = child.wait();
    }
    result
}

fn exchange(
    child: &mut Child,
    request: Vec<u8>,
    deadline: Instant,
) -> std::result::Result<SignerOutput, PublishError> {
    let mut stdin = child.stdin.take().ok_or_else(signer_error)?;
    let stdout = child.stdout.take().ok_or_else(signer_error)?;
    let (send, receive) = mpsc::channel();
    let sent = send.clone();
    // Both pipes must progress independently, including when the signer stops reading.
    thread::Builder::new()
        .spawn(move || {
            let result = stdin
                .write_all(&request)
                .map(|()| None)
                .map_err(|_| signer_error());
            drop(stdin);
            let _ = sent.send(result);
        })
        .map_err(|_| signer_error())?;
    thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = stdout
                .take(SIGNER_OUTPUT_LIMIT + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| signer_error())
                .and_then(|size| {
                    if size as u64 > SIGNER_OUTPUT_LIMIT {
                        return Err(signer_error());
                    }
                    serde_json::from_slice(&bytes)
                        .map(Some)
                        .map_err(|_| signer_error())
                });
            let _ = send.send(result);
        })
        .map_err(|_| signer_error())?;

    let mut response = None;
    for _ in 0..2 {
        let message = receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => signer_timeout(),
                RecvTimeoutError::Disconnected => signer_error(),
            })??;
        if message.is_some() {
            response = message;
        }
    }
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(signer_timeout());
        }
        if let Some(status) = child.try_wait().map_err(|_| signer_error())? {
            return if status.success() {
                response.ok_or_else(signer_error)
            } else {
                Err(signer_error())
            };
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn signer_timeout() -> PublishError {
    PublishError::Pending("DD signer timed out".into())
}

fn signer_error() -> PublishError {
    PublishError::Protocol("DD signer did not produce a valid response".into())
}

impl Config {
    fn for_plan(id: PlatformId) -> Self {
        let account = "1".to_owned();
        match id {
            PlatformId::Blackbox => Self::Blackbox {
                account,
                endpoint: None,
                auth: None,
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
                signer: None,
                signer_timeout_ms: signer_timeout_ms(),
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

fn plan(input: PlanInput) -> Result<Plan> {
    let request = read_request(&input.request)?;
    let config = input
        .config
        .as_deref()
        .map(read_config)
        .transpose()?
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

fn perform(
    config: Config,
    journal: Option<PathBuf>,
    roots: Vec<PathBuf>,
    job: Job,
) -> Result<JobOutput> {
    let journal = match journal {
        Some(path) => path,
        None => lychee_core::default_publish_journal_dir()
            .map_err(|error| CliError::new(ExitCode::CapabilityOrEnv, error.to_string()))?,
    };
    let journal = journal.as_path();
    checked_output(journal, roots.clone())?;
    if let Job::Plan(request) | Job::Execute(request) = &job
        && let Some(path) = &request.backup_output
    {
        checked_output(path, roots.clone())?;
    }
    let execute = matches!(&job, Job::Execute(_));
    block_on(async {
        match config {
            Config::Blackbox {
                account,
                endpoint,
                auth,
            } => {
                if execute {
                    credential(&auth)?;
                }
                let authorize = move |route: &str| {
                    let mut auth = credential(&auth)?;
                    Ok(Authorization {
                        cookie: auth.cookie,
                        query: auth.query_by_route.remove(route).unwrap_or_default(),
                    })
                };
                let platform = match endpoint {
                    Some(endpoint) => Blackbox::with_endpoint(&account, &endpoint, authorize)?,
                    None => Blackbox::new(&account, authorize)?,
                };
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
                signer,
                signer_timeout_ms,
            } => {
                if execute && signer.is_none() {
                    return Err(missing_auth().into());
                }
                if !(1..=120_000).contains(&signer_timeout_ms) {
                    return Err(CliError::protocol(
                        "DD signer_timeout_ms must be in 1..=120000",
                    ));
                }
                let signer = DdAuthorization {
                    signer,
                    timeout: Duration::from_millis(signer_timeout_ms),
                };
                let platform = match endpoint {
                    Some(endpoint) => Dd::with_endpoint(&author, &endpoint, signer)?,
                    None => Dd::new(&author, signer)?,
                };
                run_job(&platform, journal, &roots, job).await
            }
            Config::Modus {
                account,
                endpoint,
                device,
                token,
            } => {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signer_that_holds_stdout_open_times_out() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("pwsh");
            command.args([
                "-NoProfile",
                "-Command",
                "Start-Sleep -Seconds 2; Write-Output '{}'",
            ]);
            command
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", "exec sleep 2"]);
            command
        };
        command.current_dir(env!("CARGO_MANIFEST_DIR"));
        let result = sign_with(command, b"{}".to_vec(), Duration::from_millis(100));
        assert!(matches!(result, Err(error) if error.exit_code() == 6));
    }
}
