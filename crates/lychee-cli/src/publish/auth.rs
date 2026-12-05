use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use super::journal_path;
use crate::{
    checked_output,
    error::{CliError, Result},
    run as block_on,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use clap::{Args, ValueEnum};
use image::{GrayImage, ImageEncoder, Luma, codecs::png::PngEncoder};
use lychee_core::ExitCode;
use lychee_publish::{
    PlatformId,
    platforms::{
        blackbox::{self, BlackboxAuthClient, BlackboxQrChallenge},
        dd::{self, DdAuthClient, DdQrChallenge, nep::NepDllSigner},
        modus::{self, ModusAuthClient, ModusQrChallenge},
    },
    session::{QrPollState, SessionList, SessionStatus, SessionStore, StoredSession},
};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Clone, Copy, Deserialize, JsonSchema, ValueEnum)]
#[serde(rename_all = "lowercase")]
enum AuthPlatform {
    Dd,
    Blackbox,
    Modus,
}

impl AuthPlatform {
    fn poll_interval(self) -> Duration {
        match self {
            Self::Modus => Duration::from_secs(3),
            Self::Blackbox | Self::Dd => Duration::from_millis(1500),
        }
    }
}

impl From<AuthPlatform> for PlatformId {
    fn from(value: AuthPlatform) -> Self {
        match value {
            AuthPlatform::Dd => Self::Dd,
            AuthPlatform::Blackbox => Self::Blackbox,
            AuthPlatform::Modus => Self::Modus,
        }
    }
}

#[derive(Args, Deserialize, JsonSchema)]
pub(super) struct AuthLoginInput {
    /// Platform whose mobile app will confirm the login.
    #[arg(long)]
    platform: AuthPlatform,
    /// Require this exact account before saving the session.
    #[arg(long)]
    account: Option<String>,
    /// Directory holding the publishing journal and encrypted sessions.
    #[arg(long)]
    journal: Option<PathBuf>,
    /// Override the directory holding encrypted publishing sessions. Defaults to --journal.
    #[arg(long)]
    sessions: Option<PathBuf>,
    /// Installation containing the DD signer.
    #[arg(long)]
    dd_root: Option<PathBuf>,
    /// QR service origin (production or loopback).
    #[arg(long)]
    endpoint: Option<String>,
    /// Account API origin for DD or Blackbox.
    #[arg(long)]
    api_endpoint: Option<String>,
    /// Write the QR image to a new file. DD and Blackbox support PNG, SVG (default), or raw URL text for .txt. Omitting the path creates a temporary image.
    #[arg(long)]
    qr_out: Option<PathBuf>,
    /// Total time allowed to complete the QR login.
    #[arg(long, default_value_t = 180, value_parser = clap::value_parser!(u64).range(1..))]
    #[serde(default = "default_timeout")]
    #[schemars(range(min = 1))]
    timeout_secs: u64,
}

fn default_timeout() -> u64 {
    180
}

#[derive(Args, Deserialize, JsonSchema)]
pub(super) struct AuthListInput {
    /// List only sessions for this platform. By default, list all QR-login platforms.
    #[arg(long)]
    platform: Option<AuthPlatform>,
    /// Directory holding the publishing journal and encrypted sessions.
    #[arg(long)]
    journal: Option<PathBuf>,
    /// Override the directory holding encrypted publishing sessions. Defaults to --journal.
    #[arg(long)]
    sessions: Option<PathBuf>,
}

pub(super) fn auth_list(input: AuthListInput) -> Result<SessionList> {
    let store = SessionStore::new(journal_path(input.sessions.or(input.journal), vec![])?);
    Ok(store.list(input.platform.map(PlatformId::from))?)
}

#[derive(Args, Deserialize, JsonSchema)]
pub(super) struct AuthStatusInput {
    /// Platform holding the session.
    #[arg(long)]
    platform: AuthPlatform,
    /// Account ID used when the session was saved.
    #[arg(long)]
    account: String,
    /// Directory holding the publishing journal and encrypted sessions.
    #[arg(long)]
    journal: Option<PathBuf>,
    /// Override the directory holding encrypted publishing sessions. Defaults to --journal.
    #[arg(long)]
    sessions: Option<PathBuf>,
}

#[derive(Args, Deserialize, JsonSchema)]
pub(super) struct AuthLogoutInput {
    #[command(flatten)]
    #[serde(flatten)]
    selected: AuthStatusInput,
    /// Revoke the Blackbox session remotely before removing the local record.
    #[arg(long)]
    #[serde(default)]
    remote: bool,
    /// Blackbox account API origin for remote logout.
    #[arg(long)]
    api_endpoint: Option<String>,
}

pub(super) fn auth_status(input: AuthStatusInput) -> Result<SessionStatus> {
    let store = SessionStore::new(journal_path(input.sessions.or(input.journal), vec![])?);
    Ok(store.status(input.platform.into(), &input.account)?)
}

pub(super) fn auth_logout(input: AuthLogoutInput) -> Result<SessionStatus> {
    let AuthStatusInput {
        platform,
        account,
        journal,
        sessions,
    } = input.selected;
    let platform = platform.into();
    let store = SessionStore::new(journal_path(sessions.or(journal), vec![])?);
    if input.remote {
        if platform != PlatformId::Blackbox {
            return Err(CliError::args(
                "remote logout is supported only for Blackbox",
            ));
        }
        if let Some(session) = store.load(platform, &account)? {
            let client = BlackboxAuthClient::with_endpoint(
                input.api_endpoint.as_deref().unwrap_or(blackbox::ACCOUNT),
            )?;
            block_on(async { Ok(client.logout(&session).await?) })?;
        }
    }
    store.delete(platform, &account)?;
    Ok(store.status(platform, &account)?)
}

enum Challenge {
    Dd(DdAuthClient, DdQrChallenge, NepDllSigner),
    Blackbox(BlackboxAuthClient, BlackboxQrChallenge),
    Modus(ModusAuthClient, ModusQrChallenge),
}

fn qr_url_payload(url: &str, out: Option<&Path>) -> Result<(Vec<u8>, &'static str)> {
    let extension = out
        .and_then(Path::extension)
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if extension.eq_ignore_ascii_case("txt") {
        return Ok((url.as_bytes().to_vec(), ".txt"));
    }
    let qr = qrcode::QrCode::new(url.as_bytes())
        .map_err(|_| CliError::protocol("invalid QR payload size"))?;
    if extension.eq_ignore_ascii_case("png") {
        let image: GrayImage = qr
            .render::<Luma<u8>>()
            .quiet_zone(true)
            .module_dimensions(8, 8)
            .build();
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::L8,
            )
            .map_err(|_| CliError::protocol("cannot encode QR image"))?;
        return Ok((bytes, ".png"));
    }
    Ok((
        qr.render::<qrcode::render::svg::Color>()
            .build()
            .into_bytes(),
        ".svg",
    ))
}

impl Challenge {
    async fn start(input: &AuthLoginInput) -> Result<Self> {
        let endpoint = input.endpoint.as_deref();
        Ok(match input.platform {
            AuthPlatform::Dd => {
                let signer = NepDllSigner::open(input.dd_root.as_deref())?;
                let client = DdAuthClient::with_endpoints(
                    endpoint.unwrap_or(dd::QR_ORIGIN),
                    input.api_endpoint.as_deref().unwrap_or(dd::ORIGIN),
                )?;
                let qr = client.start_qr().await?;
                Self::Dd(client, qr, signer)
            }
            AuthPlatform::Blackbox => {
                let client = BlackboxAuthClient::with_endpoint(
                    input
                        .api_endpoint
                        .as_deref()
                        .or(endpoint)
                        .unwrap_or(blackbox::ACCOUNT),
                )?;
                let qr = client.start_app_qr().await?;
                Self::Blackbox(client, qr)
            }
            AuthPlatform::Modus => {
                let client = ModusAuthClient::with_endpoint(endpoint.unwrap_or(modus::ORIGIN))?;
                let qr = client.start_qr().await?;
                Self::Modus(client, qr)
            }
        })
    }

    fn write_qr(&self, path: Option<&Path>) -> Result<Option<tempfile::NamedTempFile>> {
        let (bytes, suffix) = match self {
            Self::Modus(_, qr) => {
                let image = qr.qr_code_image_base64.trim();
                let data = image
                    .strip_prefix("data:")
                    .and_then(|s| s.split_once(";base64,"))
                    .map_or(image, |(_, s)| s);
                let bytes = STANDARD
                    .decode(data)
                    .map_err(|_| CliError::protocol("invalid QR image encoding"))?;
                let suffix = qr_image_suffix(&bytes);
                (bytes, suffix)
            }
            Self::Dd(_, qr, _) => qr_url_payload(&qr.qr_url, path)?,
            Self::Blackbox(_, qr) => qr_url_payload(&qr.qr_url, path)?,
        };
        if let Some(path) = path {
            File::create_new(path)?.write_all(&bytes)?;
            eprintln!("QR payload saved. Scan it to continue.");
            Ok(None)
        } else {
            let mut file = tempfile::Builder::new()
                .prefix("lycheedev-login-")
                .suffix(suffix)
                .tempfile()?;
            file.write_all(&bytes)?;
            eprintln!("Scan the login QR image at {}", file.path().display());
            Ok(Some(file))
        }
    }

    async fn poll(&mut self) -> Result<(QrPollState, Option<StoredSession>)> {
        Ok(match self {
            Self::Blackbox(client, qr) => client.poll_app_qr(qr).await?,
            Self::Dd(client, qr, signer) => {
                let (state, cookie) = client.poll_qr(qr).await?;
                let session = match cookie {
                    Some(cookie) if state == QrPollState::Confirmed => {
                        Some(client.exchange_dflogin(&cookie, signer).await?)
                    }
                    _ => None,
                };
                (state, session)
            }
            Self::Modus(client, qr) => {
                let (state, token) = client.poll_qr(&qr.scene).await?;
                let session = match token {
                    Some(token) if state == QrPollState::Confirmed => {
                        Some(client.verify_session(&token, None).await?)
                    }
                    _ => None,
                };
                (state, session)
            }
        })
    }
}

pub(super) fn auth_login(input: AuthLoginInput) -> Result<SessionStatus> {
    let session_root = journal_path(
        input.sessions.clone().or_else(|| input.journal.clone()),
        vec![],
    )?;
    let qr_out = input
        .qr_out
        .as_ref()
        .map(|p| checked_output(p, vec![]))
        .transpose()?;
    let mut session = block_on(async {
        tokio::time::timeout(Duration::from_secs(input.timeout_secs), async {
            let mut login = Challenge::start(&input).await?;
            let _image = login.write_qr(qr_out.as_deref())?;
            let mut scanned = false;
            loop {
                let (state, session) = login.poll().await?;
                match state {
                    QrPollState::Waiting | QrPollState::Scanned => {
                        if !scanned && state == QrPollState::Scanned {
                            eprintln!("QR scanned. Confirm login in the mobile app.");
                            scanned = true;
                        }
                    }
                    QrPollState::Confirmed => {
                        return session.ok_or_else(|| {
                            CliError::protocol("QR confirmation omitted the session")
                        });
                    }
                    QrPollState::Expired { .. } => {
                        return Err(CliError::new(
                            ExitCode::ExternalOrBusinessFailure,
                            "login QR expired",
                        ));
                    }
                    QrPollState::ChallengeRequired { .. } => {
                        return Err(CliError::new(
                            ExitCode::CapabilityOrEnv,
                            "complete the additional verification in the platform app",
                        ));
                    }
                    QrPollState::Cancelled => {
                        return Err(CliError::new(ExitCode::Cancelled, "QR login cancelled"));
                    }
                }
                tokio::time::sleep(input.platform.poll_interval()).await;
            }
        })
        .await
        .map_err(|_| CliError::new(ExitCode::Pending, "QR login timed out"))?
    })?;
    if input
        .account
        .as_deref()
        .is_some_and(|account| account != session.account_id())
    {
        return Err(CliError::args(
            "confirmed account differs from the requested account",
        ));
    }
    if let StoredSession::Dd { dd_root, .. } = &mut session {
        *dd_root = input.dd_root;
    }
    let store = SessionStore::new(session_root);
    store.save(session.account_id(), &session)?;
    Ok(store.status(session.platform(), session.account_id())?)
}

fn qr_image_suffix(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG") {
        ".png"
    } else if bytes.starts_with(b"\xFF\xD8\xFF") {
        ".jpg"
    } else if bytes.starts_with(b"GIF8") {
        ".gif"
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ".webp"
    } else if bytes.starts_with(b"<") {
        ".svg"
    } else {
        ".txt"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_poll_delay_follows_the_selected_service() {
        assert_eq!(
            AuthPlatform::Modus.poll_interval(),
            Duration::from_millis(3000)
        );
        assert_eq!(
            AuthPlatform::Blackbox.poll_interval(),
            Duration::from_millis(1500)
        );
        assert_eq!(
            AuthPlatform::Dd.poll_interval(),
            Duration::from_millis(1500)
        );
    }

    #[test]
    fn qr_image_suffix_matches_magic_bytes() {
        assert_eq!(qr_image_suffix(b"\x89PNG\r\n\x1a\n"), ".png");
        assert_eq!(qr_image_suffix(b"\xFF\xD8\xFF\xE0\x00\x10JFIF"), ".jpg");
        assert_eq!(qr_image_suffix(b"GIF89a"), ".gif");
        assert_eq!(qr_image_suffix(b"RIFF\x00\x00\x00\x00WEBP"), ".webp");
        assert_eq!(qr_image_suffix(b"<svg/>"), ".svg");
        assert_eq!(qr_image_suffix(b"plain"), ".txt");
    }
}
