//! ModUs Creator releases, project checks and reference-checked backup changes.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Method, RequestBuilder};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use super::archive;
use super::http::{
    self, Credential, Http, PageCoverage, identifier, input, number, positive, protocol, secret,
};
use crate::engine::load_artifact;
use crate::journal::SubmissionEvidence;
use crate::metadata::{Fields, MODUS_PROJECT_FIELDS, integer, non_blank, non_empty_array};
use crate::session::{QrPollState, StoredSession};
use crate::{
    Action, Artifact, CatalogReport, Deletion, DiagnosticStage, E2E_SWEEP_PREFIX, Operation,
    PlatformId, PreflightCheck, PreflightReport, ProblemDetail, PublishError, PublishPlatform,
    PublishRequest, Readback, ReadbackOutcome, Receipt, Resource, Submission, SweepCandidate,
    SweepFailure, SweepReport,
};

pub const ORIGIN: &str = "https://app.modus.cool";
const STORAGE: &[&str] = &[
    "cdn.modus.cool",
    ".myqcloud.com",
    ".aliyuncs.com",
    ".modus.cool",
];
pub(crate) const MAX_ZIP_BYTES: usize = 200 * 1024 * 1024;
const RESTRICTED_PROJECT: u64 = 200_000_000;

/// Explicit member of a locally generated ModUs archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ZipMember {
    pub path: PathBuf,
    pub name: String,
}

/// Create a deterministic ZIP from explicit local files.
///
/// # Errors
///
/// Returns an error if the inputs are unreadable, duplicate, unsafe or too large.
pub fn pack_zip(members: &[ZipMember]) -> Result<Vec<u8>, PublishError> {
    let mut members: Vec<_> = members.iter().collect();
    members.sort_unstable_by_key(|member| &member.name);
    if members.is_empty() {
        return Err(input("select at least one ModUs ZIP member"));
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut names = HashSet::new();
    let mut remaining = MAX_ZIP_BYTES;
    for member in members {
        if !archive::safe_member(&member.name) || !names.insert(member.name.to_lowercase()) {
            return Err(input("ModUs ZIP member name is unsafe or duplicated"));
        }
        let artifact = load_artifact(&member.path, PlatformId::Modus)?;
        remaining = remaining
            .checked_sub(artifact.bytes().len())
            .ok_or_else(|| input("ModUs ZIP inputs exceed size limit"))?;
        zip.start_file(
            &member.name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .map_err(|_| input("cannot create ModUs ZIP member"))?;
        zip.write_all(artifact.bytes())
            .map_err(|_| input("cannot write ModUs ZIP member"))?;
    }
    archive::check_prefixes(&names, &names)?;
    zip.finish()
        .map(Cursor::into_inner)
        .map_err(|_| input("cannot finish ModUs ZIP"))
}

/// Released game version as understood by the ModUs author API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GameVersion {
    /// Game version label such as `"12.0.5"` or `"Classic Era"`.
    pub game_version: String,
    /// Flavor key from the server's `wow_builds` catalog, such as `wow_forever`.
    pub server: String,
}

/// The three release channels accepted by ModUs Creator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub enum ReleaseChannel {
    Release,
    Beta,
    Alpha,
}

impl ReleaseChannel {
    fn parse(value: &Value) -> Option<Self> {
        match value {
            Value::Number(n) => match n.as_u64()? {
                1 => Some(Self::Release),
                2 => Some(Self::Beta),
                3 => Some(Self::Alpha),
                _ => None,
            },
            Value::String(s) if s.eq_ignore_ascii_case("Release") => Some(Self::Release),
            Value::String(s) if s.eq_ignore_ascii_case("Beta") => Some(Self::Beta),
            Value::String(s) if s.eq_ignore_ascii_case("Alpha") => Some(Self::Alpha),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for ReleaseChannel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::parse(&Value::deserialize(d)?)
            .ok_or_else(|| serde::de::Error::custom("expected Release, Beta or Alpha"))
    }
}

/// ZIP details sent with a prepared add-on release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ZipMetadata {
    pub toc_version: String,
    pub unzip_size: u64,
}

/// Server-supplied releases available in one WoW flavor.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WowBuildGroup {
    #[serde(default)]
    pub code: u64,
    #[serde(default)]
    pub order: u64,
    #[serde(default)]
    pub versions: Vec<String>,
    #[serde(default)]
    pub name_cn: String,
    #[serde(default)]
    pub name_en: String,
    #[serde(default)]
    pub icon: String,
}

fn bearer(token: &str) -> Result<HeaderValue, PublishError> {
    let token = token.trim();
    let mut header = if token
        .get(..7)
        .is_some_and(|s| s.eq_ignore_ascii_case("Bearer "))
    {
        HeaderValue::from_str(token)
    } else {
        if token.is_empty() || token.eq_ignore_ascii_case("bearer") {
            return Err(PublishError::Capability("missing ModUs token".into()));
        }
        HeaderValue::from_str(&format!("Bearer {token}"))
    }
    .map_err(|_| PublishError::Capability("invalid ModUs token".into()))?;
    header.set_sensitive(true);
    Ok(header)
}

fn safe_modus_message(value: &Value) -> Option<String> {
    let msg = value["msg"].as_str()?.trim();
    if msg.is_empty()
        || msg.chars().count() > 240
        || msg.chars().any(char::is_control)
        || http::echoes_credential(value, msg)
    {
        return None;
    }
    Some(msg.to_owned())
}

fn is_transient_modus_msg(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("timeout")
        || lower.contains("busy")
        || lower.contains("unavailable")
        || lower.contains("rate")
        || msg.contains("超时")
        || msg.contains("繁忙")
        || msg.contains("限流")
        || msg.contains("稍后")
}

fn strip_null_fields(body: &mut Value, keep: &[&str]) {
    if let Some(map) = body.as_object_mut() {
        map.retain(|key, value| !value.is_null() || keep.contains(&key.as_str()));
    }
}

fn envelope(reply: &http::RawResponse, project_write: bool) -> Result<Value, PublishError> {
    let login = || PublishError::Capability("ModUs session expired; sign in again".into());
    match reply.status {
        200..=299 => {}
        401 => return Err(login()),
        300..=399 | 408 | 409 | 425 | 429 | 499 | 500..=599 => {
            return Err(PublishError::Pending(format!(
                "ModUs HTTP {}",
                reply.status
            )));
        }
        status if status == 403 && reply.is_html() => {
            return Err(PublishError::Capability(
                "ModUs authorization or WAF blocked request (HTTP 403 HTML)".into(),
            ));
        }
        status => return Err(PublishError::Rejected(format!("ModUs HTTP {status}"))),
    }
    let value: Value = reply.json()?;
    let code = number(&value["code"])
        .ok_or_else(|| protocol("ModUs response omitted its business code"))?;
    if let (Some(outer), Some(inner)) = (value.get("total"), value["data"].get("total"))
        && (number(outer).is_none() || number(outer) != number(inner))
    {
        return Err(protocol("ModUs pagination totals disagree"));
    }
    let detail = safe_modus_message(&value);
    match code {
        401 => Err(login()),
        403 => Err(PublishError::Capability(match detail {
            Some(msg) => format!("ModUs authorization denied (code 403): {msg}"),
            None => "ModUs authorization denied (code 403)".into(),
        })),
        200 if value["success"] != false => Ok(value),
        250 | 251 if project_write => Ok(value),
        500 => match detail {
            Some(msg) if !is_transient_modus_msg(&msg) => {
                Err(PublishError::Rejected(format!("ModUs code 500: {msg}")))
            }
            Some(msg) => Err(PublishError::Pending(format!(
                "ModUs business code 500: {msg}"
            ))),
            None => Err(PublishError::Pending("ModUs business code 500".into())),
        },
        408 | 409 | 425 | 429 | 501..=599 => Err(PublishError::Pending(match detail {
            Some(msg) => format!("ModUs business code {code}: {msg}"),
            None => format!("ModUs business code {code}"),
        })),
        _ => Err(PublishError::Rejected(match detail {
            Some(msg) => format!("ModUs rejected the request (business code {code}): {msg}"),
            None => format!("ModUs rejected the request (business code {code})"),
        })),
    }
}

fn payload(mut envelope: Value) -> Value {
    if envelope["data"].is_null()
        || envelope["rows"].is_array()
        || (envelope["data"].is_array() && envelope.get("total").is_some())
    {
        return envelope;
    }
    let mut data = envelope["data"].take();
    if let Some(fields) = data.as_object_mut()
        && let Some(total) = envelope.get("total")
    {
        fields.entry("total").or_insert_with(|| total.clone());
    }
    data
}

/// QR image and server challenge for a single interactive login.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModusQrChallenge {
    pub scene: String,
    pub qr_code_image_base64: String,
}

/// Starts a WeChat login and verifies the resulting Creator session.
pub struct ModusAuthClient {
    http: Http,
}

/// ModUs WeChat QR authentication client.
pub type ModusQrAuth = ModusAuthClient;

impl ModusAuthClient {
    /// Use the official ModUs API.
    pub fn new() -> Result<Self, PublishError> {
        Self::with_endpoint(ORIGIN)
    }

    /// Use the official origin or a loopback fixture.
    pub fn with_endpoint(origin: &str) -> Result<Self, PublishError> {
        Ok(Self {
            http: Http::new(origin, "app.modus.cool")?,
        })
    }

    pub async fn start_qr(&self) -> Result<ModusQrChallenge, PublishError> {
        let url = self.http.route("/api/system/user/wechat/qrcode/generate");
        let raw = http::raw(self.http.client.post(url)).await?;
        let value = payload(envelope(&raw, false)?);
        Ok(ModusQrChallenge {
            scene: required_text(&value, "scene")?.to_owned(),
            qr_code_image_base64: required_text(&value, "qrCodeImage")?.to_owned(),
        })
    }

    pub async fn poll_qr(
        &self,
        scene: &str,
    ) -> Result<(QrPollState, Option<String>), PublishError> {
        if scene.trim().is_empty() || matches!(scene, "." | "..") {
            return Err(input("invalid ModUs QR scene"));
        }
        let mut url = self.http.route("/api/system/user/wechat/qrcode/status");
        url.path_segments_mut()
            .map_err(|_| protocol("invalid ModUs QR endpoint"))?
            .push(scene);
        let raw = http::raw(self.http.client.get(url)).await?;
        let value = payload(envelope(&raw, false)?);
        let status = required_text(&value, "status")?;
        Ok(match status.to_ascii_uppercase().as_str() {
            "CONFIRMED" => (
                QrPollState::Confirmed,
                Some(required_text(&value, "token")?.to_owned()),
            ),
            "SCANNED" => (QrPollState::Scanned, None),
            "EXPIRED" | "TIMEOUT" => (
                QrPollState::Expired {
                    reason: "ModUs QR expired".into(),
                },
                None,
            ),
            "CANCELLED" | "CANCELED" => (QrPollState::Cancelled, None),
            _ => (QrPollState::Waiting, None),
        })
    }

    /// Verify the account and construct a session for encrypted storage.
    pub async fn verify_session(
        &self,
        token: &str,
        device_id: Option<&str>,
    ) -> Result<StoredSession, PublishError> {
        let mut request = self
            .http
            .client
            .get(self.http.route("/api/system/user/getInfo"))
            .header(AUTHORIZATION, bearer(token)?);
        if let Some(device) = device_id {
            let value = HeaderValue::from_str(device)
                .ok()
                .filter(|v| !v.is_empty())
                .ok_or_else(|| input("invalid ModUs device identity"))?;
            request = request.header("X-Device-Id", value);
        }
        let raw = http::raw(request).await?;
        let root = envelope(&raw, false)?;
        let data = root
            .get("data")
            .filter(|value| value.is_object())
            .unwrap_or(&root);
        let user = data
            .get("user")
            .or_else(|| root.get("user"))
            .unwrap_or(data);
        let admin = [user, data, &root].iter().any(|v| {
            v["roles"].as_array().is_some_and(|roles| {
                roles
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|r| r.eq_ignore_ascii_case("admin"))
            })
        });
        if user["isAddonAuthor"] != true && user["isAuthor"] != true && !admin {
            return Err(PublishError::Capability(
                "ModUs account requires an author role".into(),
            ));
        }
        Ok(StoredSession::Modus {
            user_id: record_id(user, &["userId"])?,
            token: token.to_owned(),
            device_id: device_id.map(str::to_owned),
            expire_at: None,
            author_name: ["nickName", "userName", "username"]
                .iter()
                .find_map(|key| user[key].as_str().filter(|name| !name.trim().is_empty()))
                .map(str::to_owned),
        })
    }
}

fn required_text<'a>(value: &'a Value, key: &str) -> Result<&'a str, PublishError> {
    value[key]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| protocol(&format!("ModUs response omitted {key}")))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Community {
    Import,
    Share,
}

impl Community {
    fn for_resource(resource: Resource) -> Option<Self> {
        match resource {
            Resource::WeakAura => Some(Self::Import),
            Resource::Share => Some(Self::Share),
            _ => None,
        }
    }

    fn route(self, action: &str) -> String {
        let name = match self {
            Self::Import => "import",
            Self::Share => "share",
        };
        format!("system/user/{name}/{action}")
    }

    fn id(self, row: &Value) -> Result<String, PublishError> {
        let key = match self {
            Self::Import => "importId",
            Self::Share => "shareId",
        };
        identifier(&row["id"])
            .or_else(|| identifier(&row[key]))
            .ok_or_else(|| protocol("ModUs content omitted its identity"))
    }

    fn selection(self, ids: &[String]) -> Value {
        match self {
            Self::Import => json!({"importIds": ids}),
            Self::Share => json!({"shareIds": ids}),
        }
    }

    fn body(
        self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<(Method, String, Value), PublishError> {
        let update = request.action == Action::Update;
        if request.action == Action::Upload || update != request.target.id.is_some() {
            return Err(input(
                "ModUs content create requires no ID; update requires an ID",
            ));
        }
        let mut body = request
            .metadata
            .as_object()
            .cloned()
            .ok_or_else(|| input("expected ModUs content metadata"))?;
        if let Some(artifact) = artifact {
            if self != Self::Import || body.contains_key("codeText") {
                return Err(input(
                    "only an import without codeText may use a text artifact",
                ));
            }
            let code = std::str::from_utf8(artifact.bytes())
                .map_err(|_| input("ModUs import must be UTF-8"))?;
            body.insert("codeText".into(), json!(code));
        }
        if body.is_empty() {
            return Err(input("set at least one ModUs content field"));
        }
        let version_update = self == Self::Import
            && update
            && body.contains_key("codeText")
            && body.contains_key("version")
            && body
                .keys()
                .all(|key| matches!(key.as_str(), "version" | "codeText" | "changelog"));
        for (key, value) in &body {
            let valid = match key.as_str() {
                "title" | "content" | "contentText" | "imageUrl" | "tags" => value.is_string(),
                "codeText" | "version" => self == Self::Import && non_blank(value),
                "supportAddon" => self == Self::Import && value.is_string(),
                "filePath" => self == Self::Import && value == "",
                "changelog" => version_update && value.is_string(),
                "accountName" | "roleName" => self == Self::Share && value.is_string(),
                "backupId" => self == Self::Share && number(value).is_some_and(|n| n > 0),
                "excludeWtf" => {
                    self == Self::Share
                        && (value.is_boolean() || matches!(number(value), Some(0 | 1)))
                }
                "addonsId" => identifier(value).is_some(),
                "requiredTierId" => value.is_null() || identifier(value).is_some(),
                "isPaid"
                | "isPublic"
                | "price"
                | "shareType"
                | "synchronizationType"
                | "platform"
                | "subType" => integer(value),
                _ => false,
            };
            if !valid {
                return Err(input(&format!("invalid ModUs content field {key}")));
            }
        }
        if let Some(id) = &request.target.id {
            body.insert(
                if version_update { "importId" } else { "id" }.into(),
                json!(id),
            );
        } else {
            if !body.get("title").is_some_and(non_blank) {
                return Err(input("ModUs content creation requires a title"));
            }
            match self {
                Self::Import if !body.contains_key("codeText") || !body.contains_key("version") => {
                    return Err(input("ModUs import creation requires codeText and version"));
                }
                Self::Share if !body.contains_key("backupId") => {
                    return Err(input("ModUs share creation requires backupId"));
                }
                _ => {}
            }
        }
        if version_update {
            for key in ["version", "codeText", "changelog"] {
                if let Some(s) = body.get(key).and_then(Value::as_str) {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        body.remove(key);
                    } else {
                        body.insert(key.into(), json!(trimmed));
                    }
                }
            }
            return Ok((
                Method::POST,
                self.route("version/publish"),
                Value::Object(body),
            ));
        }
        if self == Self::Import || !update {
            let platform = body.entry("platform").or_insert(json!(1)).clone();
            body.entry("synchronizationType")
                .or_insert(json!(if number(&platform) == Some(3) { 3 } else { 1 }));
        }
        if self == Self::Import {
            if !update {
                body.entry("filePath").or_insert(json!(""));
            }
        } else {
            if let Some(backup) = body.get_mut("backupId") {
                *backup = json!(number(backup).ok_or_else(|| input("invalid ModUs backupId"))?);
            }
            let exclude = body
                .get("excludeWtf")
                .is_some_and(|v| v == true || number(v) == Some(1));
            if !update || body.contains_key("excludeWtf") {
                body.insert("excludeWtf".into(), json!(u8::from(exclude)));
            }
            if exclude {
                body.insert("roleName".into(), json!(""));
                body.insert("accountName".into(), json!(""));
            }
        }
        let method = if update && self == Self::Share {
            Method::PUT
        } else {
            Method::POST
        };
        Ok((
            method,
            self.route(if update { "update" } else { "create" }),
            Value::Object(body),
        ))
    }
}

/// Grant issued for one backup object for the selected account.
pub struct ModusBackupGrant {
    pub signed_url: String,
    pub key: String,
}

type BackupGrantProvider =
    Box<dyn Fn(&str) -> Result<ModusBackupGrant, PublishError> + Send + Sync>;

/// ModUs Creator or backup client with caller-supplied account authorization.
pub struct Modus {
    http: Http,
    account: String,
    token: Credential,
    backup_grant: Option<BackupGrantProvider>,
    device: Option<String>,
    binding: String,
}

/// Compute the ModUs backup signature for `POST /api/game/data/file/getSignature`.
#[must_use]
pub fn backup_upload_sign(user_id: &str, file_name: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(user_id.as_bytes());
    hasher.update(file_name.as_bytes());
    hasher.update(b"modus_upload_sign_key_2026");
    hex::encode(hasher.finalize())
}

impl Modus {
    /// Use the fixed ModUs origin and an explicitly selected account.
    ///
    /// # Errors
    ///
    /// Returns an error if the account, device or HTTP configuration is invalid.
    pub fn new(
        account: &str,
        device: Option<&str>,
        token: impl Fn() -> Result<String, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        Self::with_endpoint(account, device, ORIGIN, token)
    }

    /// Select the official API or a literal loopback endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error for any unsupported endpoint or device.
    pub fn with_endpoint(
        account: &str,
        device: Option<&str>,
        origin: &str,
        token: impl Fn() -> Result<String, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        let http = Http::new(origin, "app.modus.cool")?;
        if device.is_some_and(|device| device.is_empty() || HeaderValue::from_str(device).is_err())
        {
            return Err(input("invalid ModUs device identity"));
        }
        let binding = format!(
            "{}#{:?}",
            http.binding(account)?,
            device.map(|device| blake3::hash(device.as_bytes()))
        );
        Ok(Self {
            http,
            account: account.to_owned(),
            token: Box::new(token),
            backup_grant: None,
            device: device.map(str::to_owned),
            binding,
        })
    }

    /// Supply the selected account's file-specific, server-issued manifest upload grants.
    #[must_use]
    pub fn with_backup_grant_provider(
        mut self,
        provider: impl Fn(&str) -> Result<ModusBackupGrant, PublishError> + Send + Sync + 'static,
    ) -> Self {
        self.backup_grant = Some(Box::new(provider));
        self
    }

    fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        build: Option<u64>,
    ) -> Result<RequestBuilder, PublishError> {
        let token = secret(&self.token)?;
        let token = if self.device.is_some() {
            token
        } else {
            bearer(token.to_str().map_err(|_| input("invalid ModUs token"))?)?
        };
        let mut request = self
            .http
            .client
            .request(method, self.http.route(&format!("/api/{path}")))
            .header(AUTHORIZATION, token);
        if let Some(device) = &self.device {
            request = request.header("X-Device-Id", device);
        }
        if let Some(build) = build {
            request = request.header("X-Server-Type", build);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        Ok(request)
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        build: Option<u64>,
    ) -> Result<Value, PublishError> {
        let project_write = method == Method::POST
            && matches!(
                path,
                "game/data/author/project/release" | "game/data/author/project/update"
            );
        let reply = http::raw(self.request(method, path, body, build)?).await?;
        Ok(payload(envelope(&reply, project_write)?))
    }

    /// Fetch the current service catalog, keyed by WoW flavor.
    pub async fn wow_builds(&self) -> Result<BTreeMap<String, WowBuildGroup>, PublishError> {
        let config = self
            .call(
                Method::POST,
                "game/data/config/detail",
                Some(&json!({"keys": ["wow_builds"]})),
                None,
            )
            .await?;
        let encoded = rows(&config)?
            .iter()
            .find(|row| row["key"] == "wow_builds")
            .and_then(|row| row["value"].as_str())
            .ok_or_else(|| protocol("ModUs config omitted wow_builds"))?;
        serde_json::from_str(encoded)
            .map_err(|err| protocol(&format!("invalid ModUs wow_builds catalog: {err}")))
    }

    async fn backup_detail(&self, id: &str, build: u64) -> Result<Value, PublishError> {
        let value = self
            .call(
                Method::GET,
                &format!("system/user/backup/detail/{id}"),
                None,
                Some(build),
            )
            .await?;
        let value = if let Some(rows) = value.as_array().filter(|rows| rows.len() == 1) {
            rows[0].clone()
        } else {
            value
        };
        if record_id(&value, &["id", "backupId"])? != id
            || number(&value["serverType"]) != Some(build)
        {
            return Err(protocol(
                "ModUs backup detail differs from the selected identity or build",
            ));
        }
        Ok(value)
    }

    /// Check whether the selected backup name differs from a desired name.
    ///
    /// # Errors
    ///
    /// Returns an error for unresolved or missing backup identities.
    pub async fn backup_changed(
        &self,
        id: &str,
        build: u64,
        name: &str,
    ) -> Result<bool, PublishError> {
        if !positive(id) || build > 5 || name.trim().is_empty() {
            return Err(input("invalid ModUs backup selection"));
        }
        let value = self.backup_detail(id, build).await?;
        let current = value["backupName"]
            .as_str()
            .or_else(|| value["name"].as_str())
            .ok_or_else(|| protocol("ModUs backup name is missing"))?;
        Ok(current != name)
    }

    async fn backup_ids(&self, build: u64) -> Result<BTreeSet<String>, PublishError> {
        let value = self
            .call(Method::GET, "system/user/backup/list", None, Some(build))
            .await?;
        let rows = rows(&value)?;
        let mut ids = BTreeSet::new();
        for row in rows {
            if !ids.insert(record_id(row, &["id", "backupId"])?) {
                return Err(protocol("ModUs backup list repeats an identity"));
            }
        }
        if value
            .get("total")
            .is_some_and(|total| number(total) != Some(ids.len() as u64))
        {
            return Err(protocol("ModUs backup list is incomplete"));
        }
        Ok(ids)
    }

    async fn owner_ids(
        &self,
        kind: Community,
        build: u64,
    ) -> Result<BTreeSet<String>, PublishError> {
        let mut coverage = PageCoverage::default();
        let mut result = BTreeSet::new();
        for page in 1..=10_000 {
            let reply = self.call(Method::POST, &kind.route("list"),
                Some(&json!({"mine": true, "platform": 0, "server": build, "pageNum": page, "pageSize": 100})), Some(build)).await?;
            let chunk = rows(&reply)?;
            let ids: Vec<_> = chunk
                .iter()
                .map(|row| kind.id(row))
                .collect::<Result<_, _>>()?;
            let complete = coverage.include(
                &reply["total"],
                chunk.len(),
                100,
                ids.iter().cloned().map(Ok),
            )?;
            result.extend(ids);
            if complete {
                return Ok(result);
            }
        }
        Err(protocol("ModUs owner pagination exceeded its limit"))
    }

    async fn content_detail(
        &self,
        kind: Community,
        server: u64,
        id: &str,
    ) -> Result<Option<Value>, PublishError> {
        let reply = self
            .call(
                Method::POST,
                &kind.route("detail"),
                Some(&kind.selection(&[id.to_owned()])),
                Some(server),
            )
            .await?;
        match rows(&reply)?.as_slice() {
            [] => Ok(None),
            [row] if kind.id(row)? == id => Ok(Some(row.clone())),
            _ => Err(protocol(
                "ModUs content detail differs from its requested identity",
            )),
        }
    }

    async fn recover_created(
        &self,
        operation: &Operation,
        baseline: BTreeSet<String>,
    ) -> Result<Receipt, PublishError> {
        // The create was accepted without a record ID. A failed lookup cannot reject that write.
        let mut original = operation.clone();
        original.baseline = Some(baseline.into_iter().collect());
        original.finalizing = true;
        match self.readback(&original, None).await {
            Ok(Readback::Verified(receipt)) => Ok(receipt),
            Err(error @ PublishError::Capability(_)) => Err(error),
            _ => Err(PublishError::Pending(
                "ModUs owner detail has not confirmed the new record".into(),
            )),
        }
    }

    async fn submit_backup(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let server = build(&request.target.project)?;
        let mut body = backup_create_body(request, artifact)?;
        let before = self.backup_ids(server).await?;
        let upload = if let Some(file) = artifact {
            let grant = if let Some(provider) = self.backup_grant.as_ref() {
                provider(file.name())?
            } else {
                let sign = backup_upload_sign(&self.account, file.name());
                let reply = http::raw(
                    self.request(Method::POST, "game/data/file/getSignature", None, None)?
                        .query(&[
                            ("fileName", file.name()),
                            ("fileType", "2"),
                            ("sign", sign.as_str()),
                        ]),
                )
                .await?;
                let data = payload(envelope(&reply, false)?);
                ModusBackupGrant {
                    signed_url: data["signedUrl"]
                        .as_str()
                        .ok_or_else(|| protocol("ModUs backup signature omitted signedUrl"))?
                        .to_owned(),
                    key: data["key"]
                        .as_str()
                        .ok_or_else(|| protocol("ModUs backup signature omitted key"))?
                        .to_owned(),
                }
            };
            if grant.key.trim().is_empty() {
                return Err(protocol("ModUs backup grant omitted its object key"));
            }
            Some((
                file,
                self.http.storage_url(&grant.signed_url, STORAGE)?,
                grant.key,
            ))
        } else {
            None
        };
        submission.claim_with_evidence(SubmissionEvidence::Baseline(
            before.iter().cloned().collect(),
        ))?;
        if let Some((file, url, key)) = upload {
            http::send_storage(
                self.http
                    .client
                    .put(url)
                    .header("Content-Type", "application/octet-stream")
                    .header("Content-Length", file.bytes().len())
                    .body(file.bytes().to_vec()),
            )
            .await?;
            let digest = submission
                .operation()
                .artifact
                .as_ref()
                .ok_or_else(|| protocol("ModUs backup has no artifact digest"))?;
            self.call(Method::POST, "game/data/file/upload/data/storage", Some(&json!({
                "fileType": 2, "cosStoreUrl": key, "originalFileName": file.name(), "fileName": file.name(),
                "fileSize": file.bytes().len(), "md5": digest.md5
            })), None).await?;
            body["manifestPath"] = json!(key);
        }
        submission.mark_finalizing()?;
        let reply = self
            .call(
                Method::POST,
                "system/user/backup/create",
                Some(&body),
                Some(server),
            )
            .await?;
        if let Ok(id) = record_id(&reply, &["backupId", "id"]) {
            return created_receipt(id, &before);
        }
        self.recover_created(submission.operation(), before).await
    }

    async fn submit_content(
        &self,
        kind: Community,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let server = build(&request.target.project)?;
        let (method, path, body) = kind.body(request, artifact)?;
        if let Some(id) = &request.target.id {
            let receipt = Receipt {
                remote_id: id.clone(),
            };
            submission.claim()?;
            submission.remember(&receipt)?;
            self.call(method, &path, Some(&body), Some(server)).await?;
            return Ok(receipt);
        }
        // The import editor can receive a successful creation without an ID. The share
        // editor receives a share code which can differ from the record's ID.
        let before = self.owner_ids(kind, server).await?;
        submission.claim_with_evidence(SubmissionEvidence::Baseline(
            before.iter().cloned().collect(),
        ))?;
        let reply = self.call(method, &path, Some(&body), Some(server)).await?;
        if let Ok(id) = kind.id(&reply) {
            return created_receipt(id, &before);
        }
        if kind == Community::Import
            && let Some(id) = identifier(&reply).filter(|id| positive(id))
        {
            return created_receipt(id, &before);
        }
        match self
            .recover_created(submission.operation(), before.clone())
            .await
        {
            Ok(receipt) => Ok(receipt),
            Err(err) => {
                // ModUs `share/list` and `import/list` can briefly lag behind create,
                // and Import IDs may be 16-digit zero-padded strings (rejected by
                // `positive`). Verify any candidate string ID returned in `data`
                // directly against `detail` before trusting it.
                if let Some(candidate) = identifier(&reply)
                    && !before.contains(&candidate)
                    && self
                        .content_detail(kind, server, &candidate)
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                {
                    return created_receipt(candidate, &before);
                }
                Err(err)
            }
        }
    }

    async fn backup_references(&self, backup: &str) -> Result<(), PublishError> {
        let mut associations = BTreeMap::new();
        for build in 0..=5 {
            let mut coverage = PageCoverage::default();
            let mut complete = false;
            for page in 1..=10_000 {
                let value = self
                    .call(
                        Method::POST,
                        "system/user/share/list",
                        Some(&json!({
                            "mine": true, "server": build, "shareType": 0,
                            "pageNum": page, "pageSize": 100, "platform": 0
                        })),
                        Some(build),
                    )
                    .await?;
                let chunk = rows(&value)?;
                let ids = chunk
                    .iter()
                    .map(|row| Community::Share.id(row))
                    .collect::<Result<Vec<_>, _>>()?;
                complete = coverage.include(
                    &value["total"],
                    chunk.len(),
                    100,
                    ids.iter().cloned().map(Ok),
                )?;
                if !ids.is_empty() {
                    let reply = self
                        .call(
                            Method::POST,
                            "system/user/share/detail",
                            Some(&json!({"shareIds": ids})),
                            Some(build),
                        )
                        .await?;
                    let details = rows(&reply)?;
                    let mut expected: HashSet<_> = ids.iter().collect();
                    for detail in details {
                        let id = Community::Share.id(detail)?;
                        if !expected.remove(&id) {
                            return Err(protocol(
                                "ModUs share detail did not match the original page",
                            ));
                        }
                        let target = record_id(detail, &["backupId"])?;
                        if target == backup {
                            return Err(PublishError::Rejected(
                                "ModUs backup is referenced by an account share".into(),
                            ));
                        }
                        if associations
                            .insert(id, target.clone())
                            .is_some_and(|previous| previous != target)
                        {
                            return Err(protocol("ModUs share association changed between builds"));
                        }
                    }
                    if !expected.is_empty() {
                        return Err(protocol("ModUs share details are incomplete"));
                    }
                }
                if complete {
                    break;
                }
            }
            if !complete {
                return Err(protocol("ModUs share pagination exceeded its limit"));
            }
        }
        Ok(())
    }

    async fn release_in_project(&self, project: &str, id: &str) -> Result<bool, PublishError> {
        let project = project
            .parse::<u64>()
            .map_err(|_| input("invalid ModUs project ID"))?;
        let mut coverage = PageCoverage::default();
        for page in 1..=10_000 {
            let value = self.call(Method::POST, "game/data/author/project/file/list", Some(&json!({
                "projectId": project, "pageNum": page, "pageSize": 100, "isAsc": "desc", "orderByColumn": "dateCreated"
            })), None).await?;
            let chunk = rows(&value)?;
            let ids: Vec<_> = chunk
                .iter()
                .map(|row| record_id(row, &["fileId", "id"]))
                .collect::<Result<_, _>>()?;
            let complete = coverage.include(
                &value["total"],
                chunk.len(),
                100,
                ids.iter().cloned().map(Ok),
            )?;
            if ids.iter().any(|file| file == id) {
                return Ok(true);
            }
            if complete {
                return Ok(false);
            }
        }
        Err(protocol("ModUs project file pagination exceeded its limit"))
    }

    async fn submit_release(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let project = &request.target.project;
        let id = if request.action == Action::Update {
            request
                .target
                .id
                .clone()
                .ok_or_else(|| input("missing ModUs file ID"))?
        } else {
            // The fileId endpoint reserves a new remote ID even though it uses GET.
            submission.claim()?;
            let value = self
                .call(
                    Method::GET,
                    &format!("game/data/author/project/fileId/{project}"),
                    None,
                    None,
                )
                .await?;
            record_id(&value, &["fileId", "id"])?
        };
        let receipt = Receipt {
            remote_id: id.clone(),
        };
        let mut body = request.metadata.clone();
        strip_null_fields(&mut body, &["changelog"]);
        if let Some(channel) = body.get_mut("type") {
            *channel = json!(
                ReleaseChannel::parse(channel)
                    .ok_or_else(|| input("invalid ModUs release type"))?
            );
        }
        if let Some(changelog) = body.get("changelog").and_then(Value::as_str) {
            let trimmed = changelog.trim();
            if trimmed.is_empty() && request.action == Action::Upload {
                body.as_object_mut()
                    .ok_or_else(|| input("invalid release metadata"))?
                    .remove("changelog");
            } else {
                body["changelog"] = json!(if trimmed.is_empty() {
                    "<null>"
                } else {
                    trimmed
                });
            }
        }
        body["projectId"] = json!(
            project
                .parse::<u64>()
                .map_err(|_| input("invalid ModUs project ID"))?
        );
        let update = request.action == Action::Update;
        if update {
            body["fileId"] = json!(
                id.parse::<u64>()
                    .map_err(|_| input("invalid ModUs file ID"))?
            );
        }
        submission.remember(&receipt)?;
        let register = if update {
            "game/data/author/project/file/update"
        } else {
            "game/data/author/project/upload"
        };
        if let Some(artifact) = artifact {
            let metadata = inspect_zip(artifact)?;
            let digest = submission
                .operation()
                .artifact
                .as_ref()
                .ok_or_else(|| protocol("missing release fingerprint"))?;
            let grant = self
                .call(
                    Method::GET,
                    &format!("game/data/author/project/file/upload/signature/{project}/{id}"),
                    None,
                    None,
                )
                .await?;
            let url = self
                .http
                .storage_url(required_text(&grant, "signedUrl")?, STORAGE)?;
            let path = grant["key"]
                .as_str()
                .or_else(|| grant["path"].as_str())
                .filter(|s| !s.trim().is_empty())
                .map_or_else(
                    || format!("modus/wow/addons/{project}/files/{id}.zip"),
                    str::to_owned,
                );
            if update {
                submission.claim()?;
            }
            http::send_storage(
                self.http
                    .client
                    .put(url)
                    .header("Content-Type", "application/zip")
                    .header("Content-Length", digest.bytes)
                    .body(artifact.bytes().to_vec()),
            )
            .await?;
            body["path"] = json!(path);
            body["md5"] = json!(digest.md5);
            body["zipSize"] = json!(digest.bytes);
            body["unzipSize"] = json!(metadata.unzip_size);
            body["tocVersion"] = json!(metadata.toc_version);
        } else {
            submission.claim()?;
        }
        self.call(Method::POST, register, Some(&body), None).await?;
        Ok(receipt)
    }
}

impl PublishPlatform for Modus {
    fn id(&self) -> PlatformId {
        PlatformId::Modus
    }

    fn binding(&self) -> &str {
        &self.binding
    }

    fn validate(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError> {
        let project_id =
            |id: &str| positive(id) && id.parse::<u64>().unwrap_or_default() >= RESTRICTED_PROJECT;
        match (request.target.resource, request.action, artifact) {
            (Resource::Plugin, Action::Upload | Action::Update, artifact)
                if request.action == Action::Update || artifact.is_some() =>
            {
                let mut problems = Vec::new();
                if !project_id(&request.target.project) {
                    problems.push(format!(
                        "ModUs target.project must be a ModUs project ID of at least \
                         {RESTRICTED_PROJECT}; got {:?}",
                        request.target.project
                    ));
                }
                if request.action == Action::Upload && request.target.id.is_some() {
                    problems.push(
                        "ModUs upload must not set target.id; use action update for an existing file"
                            .into(),
                    );
                }
                if request.target.id.as_deref().is_some_and(|id| !positive(id)) {
                    problems.push("ModUs target.id must be the positive integer file ID".into());
                }
                if let Some(artifact) = artifact
                    && let Err(err) = inspect_zip(artifact)
                {
                    problems.push(err.to_string());
                }
                let fields = Fields::new("ModUs release metadata", &request.metadata);
                let version_format = "non-empty array of {gameVersion, server} pairs";
                let fields = if request.action == Action::Upload {
                    fields
                        .required("version", "non-blank string", non_blank)
                        .required("type", "Release, Beta or Alpha", |v| {
                            ReleaseChannel::parse(v).is_some()
                        })
                        .required(
                            "supportedGameVersionsReqs",
                            version_format,
                            non_empty_array(game_version),
                        )
                } else {
                    fields
                        .optional("version", "non-blank string", non_blank)
                        .optional("type", "Release, Beta or Alpha", |v| {
                            ReleaseChannel::parse(v).is_some()
                        })
                        .optional(
                            "supportedGameVersionsReqs",
                            version_format,
                            non_empty_array(game_version),
                        )
                };
                if let Err(err) = fields
                    .optional("changelog", "string", Value::is_string)
                    .rule(
                        artifact.is_some()
                            || request.metadata.as_object().is_some_and(|m| !m.is_empty()),
                        "set at least one release field",
                    )
                    .deny_unknown()
                    .finish()
                {
                    problems.push(err.to_string());
                }
                if !problems.is_empty() {
                    return Err(input(&problems.join("; ")));
                }
            }
            (Resource::Project, Action::Create | Action::Update, None) => {
                if request.action == Action::Create && request.target.id.is_some() {
                    return Err(input("ModUs project create must not set target.id"));
                }
                if request
                    .target
                    .id
                    .as_deref()
                    .is_some_and(|id| !project_id(id))
                {
                    return Err(input(&format!(
                        "ModUs target.id must be a ModUs project ID of at least {RESTRICTED_PROJECT}"
                    )));
                }
                let fields = Fields::new("ModUs project metadata", &request.metadata);
                let fields = if request.action == Action::Create {
                    fields.required("name", "non-blank string", non_blank)
                } else {
                    fields.allow(&["name"])
                };
                fields
                    .allow(&MODUS_PROJECT_FIELDS[1..])
                    .rule(
                        request
                            .metadata
                            .as_object()
                            .is_some_and(|map| !map.is_empty()),
                        &format!("set at least one of: {}", MODUS_PROJECT_FIELDS.join(", ")),
                    )
                    .deny_unknown()
                    .finish()?;
                validate_project_fields(&request.metadata, request.action)?;
            }
            (Resource::Backup, Action::Create | Action::Upload, artifact) => {
                backup_create_body(request, artifact)?;
            }
            (Resource::WeakAura | Resource::Share, Action::Create | Action::Update, artifact) => {
                build(&request.target.project)?;
                let kind = Community::for_resource(request.target.resource)
                    .ok_or_else(|| input("invalid ModUs resource"))?;
                kind.body(request, artifact)?;
            }
            (Resource::Backup, Action::Update, None) => {
                build(&request.target.project)?;
                if request.target.id.as_deref().is_none_or(|id| !positive(id)) {
                    return Err(input(
                        "ModUs backup target.id must be the positive integer backup ID",
                    ));
                }
                Fields::new("ModUs backup rename metadata", &request.metadata)
                    .required("backupName", "non-blank string", non_blank)
                    .deny_unknown()
                    .finish()?;
            }
            (resource, action, artifact) => {
                return Err(input(&format!(
                    "unsupported ModUs resource {resource}, action {action}, {} artifact",
                    if artifact.is_some() { "with" } else { "no" }
                )));
            }
        }
        Ok(vec![
            "explicit ModUs publishing credential".into(),
            "access to selected resource and any referenced storage".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, artifact: Option<&Artifact>) -> Option<String> {
        let resource = request.target.resource;
        let mut hashes = BTreeMap::new();
        if let Some(kind) = Community::for_resource(resource) {
            let (_, _, body) = kind.body(request, artifact).ok()?;
            for key in request
                .metadata
                .as_object()?
                .keys()
                .map(String::as_str)
                .chain(artifact.map(|_| "codeText"))
            {
                if let Some(value) = body.get(key) {
                    hashes.insert(key.to_owned(), field_hash(resource, key, value));
                }
            }
        } else {
            for (key, value) in request.metadata.as_object()? {
                hashes.insert(key.clone(), field_hash(resource, key, value));
            }
        }
        serde_json::to_string(&hashes).ok()
    }

    fn preflight(&self, _: &PublishRequest) -> Result<(), PublishError> {
        secret(&self.token)?;
        Ok(())
    }

    async fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        match request.target.resource {
            Resource::Plugin => self.submit_release(submission, request, artifact).await,
            Resource::Project => {
                let mut body = request.metadata.clone();
                strip_null_fields(&mut body, &[]);
                if let Some(categories) = body.get_mut("categories")
                    && let Some(csv) = category_csv(categories)
                {
                    *categories = Value::String(csv);
                }
                if let Some(license) = body.get_mut("license")
                    && license.is_object()
                {
                    *license = Value::String(
                        serde_json::to_string(license)
                            .map_err(|_| input("invalid ModUs license object"))?,
                    );
                }
                let previous_id = request.target.id.as_ref();
                if previous_id.is_none() {
                    if let Some(path) = body
                        .as_object_mut()
                        .and_then(|map| map.remove("logoFile"))
                        .and_then(|v| v.as_str().map(str::to_owned))
                    {
                        let image = http::read_local_image(&path)?;
                        let encoded = STANDARD.encode(&image.bytes);
                        body["screenshotBase64sReqs"] = json!({
                            "name": image.file_name,
                            "screenshotBase64s": encoded,
                        });
                        if body.get("images").is_none() {
                            body["images"] = json!(0);
                        }
                    } else if let Some(reqs) = body
                        .get_mut("screenshotBase64sReqs")
                        .and_then(Value::as_object_mut)
                    {
                        if let Some(raw) = reqs
                            .get("screenshotBase64s")
                            .and_then(Value::as_str)
                            .map(strip_data_uri_prefix)
                            .map(str::to_owned)
                        {
                            reqs.insert("screenshotBase64s".into(), Value::String(raw));
                        }
                        if body.get("images").is_none() {
                            body["images"] = json!(0);
                        }
                    }
                    if body.get("synchronizationType").is_none() {
                        body["synchronizationType"] = json!(1);
                    }
                }
                let route = if let Some(id) = previous_id {
                    body["projectId"] = json!(
                        id.parse::<u64>()
                            .map_err(|_| input("invalid ModUs project ID"))?
                    );
                    "game/data/author/project/update"
                } else {
                    "game/data/author/project/release"
                };
                submission.claim()?;
                if let Some(id) = previous_id {
                    submission.remember(&Receipt {
                        remote_id: id.clone(),
                    })?;
                }
                let reply = self.call(Method::POST, route, Some(&body), None).await?;
                let remote_id = match previous_id {
                    Some(id) => id.clone(),
                    None => record_id(&reply, &["projectId", "id"])?,
                };
                Ok(Receipt { remote_id })
            }
            Resource::Backup if request.action != Action::Update => {
                self.submit_backup(submission, request, artifact).await
            }
            Resource::Backup => {
                let id = request
                    .target
                    .id
                    .as_ref()
                    .ok_or_else(|| input("missing ModUs backup ID"))?;
                let server = build(&request.target.project)?;
                let name = request.metadata["backupName"]
                    .as_str()
                    .ok_or_else(|| input("missing ModUs backup name"))?;
                let receipt = Receipt {
                    remote_id: id.clone(),
                };
                let changed = self.backup_changed(id, server, name).await?;
                submission.claim()?;
                submission.remember(&receipt)?;
                if changed {
                    self.call(
                        Method::POST,
                        "system/user/backup/update",
                        Some(&json!({"id": id, "backupName": name})),
                        Some(server),
                    )
                    .await?;
                }
                Ok(receipt)
            }
            Resource::WeakAura => {
                self.submit_content(Community::Import, submission, request, artifact)
                    .await
            }
            Resource::Share => {
                self.submit_content(Community::Share, submission, request, artifact)
                    .await
            }
        }
    }

    async fn readback(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<Readback, PublishError> {
        self.readback_with_diagnostic(operation, receipt)
            .await
            .map(|outcome| outcome.readback)
    }

    async fn readback_with_diagnostic(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<ReadbackOutcome, PublishError> {
        let recovered;
        let receipt = if let Some(receipt) = receipt {
            receipt
        } else if operation.action == Action::Update
            && let Some(id) = &operation.target.id
        {
            recovered = Receipt {
                remote_id: id.clone(),
            };
            &recovered
        } else if let Some(kind) = Community::for_resource(operation.target.resource)
            && let Some(ids) = &operation.baseline
        {
            recovered = new_owner_id(
                &self
                    .owner_ids(kind, build(&operation.target.project)?)
                    .await?,
                &ids.iter().cloned().collect(),
            )?;
            &recovered
        } else if operation.target.resource == Resource::Backup
            && operation.finalizing
            && let Some(ids) = &operation.baseline
        {
            recovered = new_owner_id(
                &self.backup_ids(build(&operation.target.project)?).await?,
                &ids.iter().cloned().collect(),
            )?;
            &recovered
        } else {
            return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "ModUs operation has no saved receipt or finalized baseline",
            )));
        };
        let id = &receipt.remote_id;
        if operation.action != Action::Update
            && operation
                .baseline
                .as_ref()
                .is_some_and(|ids| ids.contains(id))
        {
            return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                DiagnosticStage::Readback,
                vec!["remote_id".into()],
                "ModUs receipt ID matches a pre-existing baseline record",
            )));
        }
        let mut fields: BTreeMap<String, String> =
            serde_json::from_str(operation.evidence.as_deref().unwrap_or("{}"))
                .map_err(|_| protocol("invalid original ModUs readback fields"))?;
        let unverified_image_mutation = fields.contains_key("imagesOps")
            || (operation.action != Action::Create
                && fields.keys().any(|key| {
                    matches!(
                        key.as_str(),
                        "screenshotBase64sReqs" | "images" | "logoFile"
                    )
                }));
        if unverified_image_mutation {
            // Project detail does not provide a reliable image-byte readback.
            return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "ModUs project image updates cannot be verified by detail readback",
            )));
        }
        let value = match operation.target.resource {
            Resource::Plugin => {
                let detail = self
                    .call(
                        Method::GET,
                        &format!("game/data/author/project/file/detail/{id}"),
                        None,
                        None,
                    )
                    .await?;
                if record_id(&detail, &["fileId", "id"])? != *id
                    || match detail.get("projectId").filter(|v| !v.is_null()) {
                        Some(parent) => {
                            identifier(parent).as_ref() != Some(&operation.target.project)
                        }
                        None => {
                            !self
                                .release_in_project(&operation.target.project, id)
                                .await?
                        }
                    }
                {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                        DiagnosticStage::Readback,
                        vec!["projectId".into(), "fileId".into()],
                        "ModUs file detail does not match original project or file ID",
                    )));
                }
                if let Some(digest) = &operation.artifact {
                    let path = required_text(&detail, "path")?;
                    let url = if path.contains("://") {
                        self.http.storage_url(path, &["cdn.modus.cool"])?
                    } else {
                        self.http.storage_url(
                            &format!("https://cdn.modus.cool/{}", path.trim_start_matches('/')),
                            &["cdn.modus.cool"],
                        )?
                    };
                    let cdn_matches = url.query().is_none()
                        && http::matches_bytes(self.http.client.get(url), digest).await?;
                    // Overwriting an existing release path can hit stale CDN edge cache
                    // even after COS PUT and file/detail already reflect the new MD5/size.
                    let detail_digest_matches = operation.action == Action::Update
                        && detail["md5"]
                            .as_str()
                            .is_some_and(|m| m.eq_ignore_ascii_case(&digest.md5))
                        && number(&detail["zipSize"]) == Some(digest.bytes);
                    if !cdn_matches && !detail_digest_matches {
                        return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                            DiagnosticStage::Readback,
                            vec!["artifact".into()],
                            "ModUs CDN release file bytes do not match uploaded ZIP",
                        )));
                    }
                }
                detail
            }
            Resource::Project => {
                let value = self
                    .call(
                        Method::GET,
                        &format!("game/data/author/project/detail/{id}"),
                        None,
                        None,
                    )
                    .await?;
                if record_id(&value, &["projectId", "id"])? != *id {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                        DiagnosticStage::Readback,
                        vec!["projectId".into()],
                        "ModUs project detail ID does not match receipt",
                    )));
                }
                if operation.action == Action::Create
                    && (fields.remove("screenshotBase64sReqs").is_some()
                        || fields.remove("logoFile").is_some())
                    && !value["logo"].as_str().is_some_and(|s| !s.trim().is_empty())
                {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                        DiagnosticStage::Readback,
                        vec!["logo".into()],
                        "ModUs project detail has not published the uploaded logo",
                    )));
                }
                value
            }
            Resource::Backup => {
                let detail = self
                    .backup_detail(id, build(&operation.target.project)?)
                    .await?;
                if let Some(digest) = &operation.artifact {
                    let key = required_text(&detail, "manifestPath")?;
                    let raw = if key.contains("://") {
                        key.to_owned()
                    } else {
                        format!("https://cdn.modus.cool/{}", key.trim_start_matches('/'))
                    };
                    let url = self.http.storage_url(&raw, &["cdn.modus.cool"])?;
                    if url.query().is_some()
                        || !http::matches_bytes(self.http.client.get(url), digest).await?
                    {
                        return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                            DiagnosticStage::Readback,
                            vec!["manifest".into()],
                            "ModUs backup manifest bytes do not match uploaded manifest",
                        )));
                    }
                }
                detail
            }
            resource @ (Resource::WeakAura | Resource::Share) => {
                let kind = Community::for_resource(resource)
                    .ok_or_else(|| input("invalid ModUs resource"))?;
                let Some(detail) = self
                    .content_detail(kind, build(&operation.target.project)?, id)
                    .await?
                else {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                        DiagnosticStage::Readback,
                        "ModUs community item is not yet visible in detail endpoint",
                    )));
                };
                if resource == Resource::WeakAura
                    && operation.action == Action::Update
                    && fields.contains_key("version")
                    && fields.contains_key("codeText")
                    && fields
                        .keys()
                        .all(|key| matches!(key.as_str(), "version" | "codeText" | "changelog"))
                    && detail["versionList"].as_array().is_some_and(|versions| {
                        versions
                            .iter()
                            .any(|v| fields_diff(resource, operation.action, &fields, v).is_empty())
                    })
                {
                    return Ok(ReadbackOutcome::verified(receipt.clone()));
                }
                detail
            }
        };
        let mismatched = fields_diff(operation.target.resource, operation.action, &fields, &value);
        Ok(if mismatched.is_empty() {
            ReadbackOutcome::verified(receipt.clone())
        } else {
            ReadbackOutcome::pending(ProblemDetail::mismatch(
                DiagnosticStage::Readback,
                mismatched,
                "ModUs readback fields do not yet match submitted metadata",
            ))
        })
    }

    async fn preflight_online(
        &self,
        request: &PublishRequest,
        _artifact: Option<&Artifact>,
    ) -> Result<PreflightReport, PublishError> {
        let mut checks = Vec::new();
        let mut ok = true;
        let builds = self.wow_builds().await?;
        checks.push(PreflightCheck {
            name: "modus_wow_builds".into(),
            ok: !builds.is_empty(),
            detail: format!(
                "ModUs wow_builds catalog loaded ({} group(s))",
                builds.len()
            ),
        });
        ok &= !builds.is_empty();
        match request.target.resource {
            Resource::Plugin => {
                let project = &request.target.project;
                let detail = self
                    .call(
                        Method::GET,
                        &format!("game/data/author/project/detail/{project}"),
                        None,
                        None,
                    )
                    .await?;
                let project_ok = record_id(&detail, &["projectId", "id"]).ok().as_deref()
                    == Some(project.as_str());
                checks.push(PreflightCheck {
                    name: "modus_project_detail".into(),
                    ok: project_ok,
                    detail: if project_ok {
                        format!("ModUs project {project} is readable")
                    } else {
                        format!("ModUs project {project} detail identity mismatch")
                    },
                });
                ok &= project_ok;
            }
            Resource::Project => {
                if let Some(id) = request.target.id.as_deref() {
                    let detail = self
                        .call(
                            Method::GET,
                            &format!("game/data/author/project/detail/{id}"),
                            None,
                            None,
                        )
                        .await?;
                    let project_ok =
                        record_id(&detail, &["projectId", "id"]).ok().as_deref() == Some(id);
                    checks.push(PreflightCheck {
                        name: "modus_project_detail".into(),
                        ok: project_ok,
                        detail: format!("ModUs project {id} readable={project_ok}"),
                    });
                    ok &= project_ok;
                }
            }
            Resource::Backup => {
                let server = build(&request.target.project)?;
                let ids = self.backup_ids(server).await?;
                let id_ok = request
                    .target
                    .id
                    .as_deref()
                    .is_none_or(|id| ids.contains(id));
                checks.push(PreflightCheck {
                    name: "modus_backup_list".into(),
                    ok: id_ok,
                    detail: format!(
                        "ModUs build {server} backup list readable ({} item(s))",
                        ids.len()
                    ),
                });
                ok &= id_ok;
            }
            resource @ (Resource::WeakAura | Resource::Share) => {
                let server = build(&request.target.project)?;
                if let Some(kind) = Community::for_resource(resource) {
                    let ids = self.owner_ids(kind, server).await?;
                    let id_ok = request
                        .target
                        .id
                        .as_deref()
                        .is_none_or(|id| ids.contains(id));
                    checks.push(PreflightCheck {
                        name: "modus_community_list".into(),
                        ok: id_ok,
                        detail: format!(
                            "ModUs build {server} {resource} list readable ({} item(s))",
                            ids.len()
                        ),
                    });
                    ok &= id_ok;
                }
            }
        }
        Ok(PreflightReport {
            platform: PlatformId::Modus,
            ok,
            binding: self.binding.clone(),
            checks,
        })
    }

    async fn catalog(
        &self,
        resource: Option<Resource>,
        project: Option<&str>,
    ) -> Result<CatalogReport, PublishError> {
        let builds = self.wow_builds().await?;
        let game_versions = serde_json::to_value(&builds)
            .map_err(|_| protocol("failed to serialize ModUs wow_builds"))?;
        let categories = http::scrub_json(
            &self
                .call(Method::GET, "plugin/list/Categories", None, None)
                .await?,
        );
        let items = match resource.unwrap_or(Resource::Project) {
            Resource::Project => {
                if let Some(id) = project {
                    let detail = self
                        .call(
                            Method::GET,
                            &format!("game/data/author/project/detail/{id}"),
                            None,
                            None,
                        )
                        .await?;
                    vec![http::scrub_json(&detail)]
                } else {
                    let reply = self
                        .call(
                            Method::POST,
                            "game/data/author/project/list",
                            Some(&json!({"pageNum": 1, "pageSize": 100})),
                            None,
                        )
                        .await?;
                    extract_modus_rows(&reply)
                        .into_iter()
                        .map(|row| http::scrub_json(&row))
                        .collect()
                }
            }
            Resource::Plugin => {
                let id = project
                    .ok_or_else(|| input("ModUs plugin catalog requires --project <project_id>"))?;
                let pid = id
                    .parse::<u64>()
                    .map_err(|_| input("ModUs plugin catalog requires a numeric --project ID"))?;
                let reply = self
                    .call(
                        Method::POST,
                        "game/data/author/project/file/list",
                        Some(&json!({"projectId": pid, "pageNum": 1, "pageSize": 100})),
                        None,
                    )
                    .await?;
                extract_modus_rows(&reply)
                    .into_iter()
                    .map(|row| http::scrub_json(&row))
                    .collect()
            }
            Resource::Backup => {
                let server = build(project.ok_or_else(|| {
                    input("ModUs backup catalog requires --project <build 0-5>")
                })?)?;
                let reply = self
                    .call(
                        Method::POST,
                        "system/user/backup/list",
                        Some(&json!({"pageNum": 1, "pageSize": 100})),
                        Some(server),
                    )
                    .await?;
                extract_modus_rows(&reply)
                    .into_iter()
                    .map(|row| http::scrub_json(&row))
                    .collect()
            }
            other @ (Resource::WeakAura | Resource::Share) => {
                let server = build(project.ok_or_else(|| {
                    input("ModUs weak_aura/share catalog requires --project <build 0-5>")
                })?)?;
                let kind = Community::for_resource(other)
                    .ok_or_else(|| input("invalid ModUs resource"))?;
                let reply = self
                    .call(
                        Method::POST,
                        &kind.route("list"),
                        Some(&json!({
                            "mine": true,
                            "platform": 0,
                            "server": server,
                            "pageNum": 1,
                            "pageSize": 100
                        })),
                        Some(server),
                    )
                    .await?;
                extract_modus_rows(&reply)
                    .into_iter()
                    .map(|row| http::scrub_json(&row))
                    .collect()
            }
        };
        Ok(CatalogReport {
            platform: PlatformId::Modus,
            resource,
            project: project.map(str::to_owned),
            game_versions,
            categories,
            items,
        })
    }

    async fn sweep_orphans(
        &self,
        prefix: &str,
        dry_run: bool,
    ) -> Result<SweepReport, PublishError> {
        if !prefix.starts_with(E2E_SWEEP_PREFIX) {
            return Err(PublishError::Selection(format!(
                "ModUs sweeper requires prefix starting with '{E2E_SWEEP_PREFIX}'"
            )));
        }
        let mut matched = Vec::new();
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        // Sweep Shares and WeakAuras before Backups across all 6 WoW builds.
        for server in 0..=5u64 {
            let project = server.to_string();
            for (resource, kind) in [
                (Resource::Share, Community::Share),
                (Resource::WeakAura, Community::Import),
            ] {
                let ids = match self.owner_ids(kind, server).await {
                    Ok(ids) => ids,
                    Err(_) => continue,
                };
                for id in ids {
                    let Ok(Some(detail)) = self.content_detail(kind, server, &id).await else {
                        continue;
                    };
                    let label = detail["title"]
                        .as_str()
                        .or_else(|| detail["name"].as_str())
                        .unwrap_or("");
                    if label.starts_with(prefix) {
                        matched.push(SweepCandidate {
                            resource,
                            project: project.clone(),
                            remote_id: id,
                            label: label.to_owned(),
                        });
                    }
                }
            }
            if let Ok(ids) = self.backup_ids(server).await {
                for id in ids {
                    let Ok(detail) = self.backup_detail(&id, server).await else {
                        continue;
                    };
                    let label = detail["backupName"]
                        .as_str()
                        .or_else(|| detail["name"].as_str())
                        .unwrap_or("");
                    if label.starts_with(prefix) {
                        matched.push(SweepCandidate {
                            resource: Resource::Backup,
                            project: project.clone(),
                            remote_id: id,
                            label: label.to_owned(),
                        });
                    }
                }
            }
        }
        if !dry_run {
            for candidate in &matched {
                if !candidate.label.starts_with(prefix) {
                    continue;
                }
                let server = build(&candidate.project)?;
                let route = match candidate.resource {
                    Resource::Share => format!("system/user/share/delete/{}", candidate.remote_id),
                    Resource::WeakAura => {
                        format!("system/user/import/delete/{}", candidate.remote_id)
                    }
                    Resource::Backup => {
                        format!("system/user/backup/delete/{}", candidate.remote_id)
                    }
                    _ => continue,
                };
                match self.call(Method::DELETE, &route, None, Some(server)).await {
                    Ok(_) => deleted.push(candidate.clone()),
                    Err(error) => failed.push(SweepFailure {
                        candidate: candidate.clone(),
                        reason: error.to_string(),
                    }),
                }
            }
        }
        Ok(SweepReport {
            platform: PlatformId::Modus,
            prefix: prefix.to_owned(),
            dry_run,
            matched,
            deleted,
            failed,
        })
    }

    async fn check_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<(), PublishError> {
        if let Some(kind) = Community::for_resource(operation.target.resource) {
            let server = build(&operation.target.project)?;
            if !self
                .owner_ids(kind, server)
                .await?
                .contains(&receipt.remote_id)
                || self
                    .content_detail(kind, server, &receipt.remote_id)
                    .await?
                    .is_none()
            {
                return Err(protocol(
                    "ModUs content is absent from the original account and build",
                ));
            }
            return Ok(());
        }
        if operation.target.resource == Resource::Plugin {
            let detail = self
                .call(
                    Method::GET,
                    &format!("game/data/author/project/file/detail/{}", receipt.remote_id),
                    None,
                    None,
                )
                .await?;
            if record_id(&detail, &["fileId", "id"])? != receipt.remote_id
                || match detail.get("projectId").filter(|v| !v.is_null()) {
                    Some(parent) => identifier(parent).as_ref() != Some(&operation.target.project),
                    None => {
                        !self
                            .release_in_project(&operation.target.project, &receipt.remote_id)
                            .await?
                    }
                }
            {
                return Err(protocol(
                    "ModUs release file differs from the original project or file identity",
                ));
            }
            return Ok(());
        }
        if operation.target.resource == Resource::Project {
            let detail = self
                .call(
                    Method::GET,
                    &format!("game/data/author/project/detail/{}", receipt.remote_id),
                    None,
                    None,
                )
                .await?;
            if record_id(&detail, &["projectId", "id"])? != receipt.remote_id {
                return Err(protocol(
                    "ModUs project detail differs from the original project identity",
                ));
            }
            return Ok(());
        }
        if operation.target.resource != Resource::Backup {
            return Err(PublishError::Capability(
                "ModUs public reference lookup is unavailable for this resource".into(),
            ));
        }
        let build = build(&operation.target.project)?;
        if !self.backup_ids(build).await?.contains(&receipt.remote_id) {
            return Err(protocol("ModUs backup is absent from the original list"));
        }
        self.backup_detail(&receipt.remote_id, build).await?;
        self.backup_references(&receipt.remote_id).await
    }

    async fn delete(&self, deletion: &Deletion<'_>) -> Result<(), PublishError> {
        let operation = deletion.operation();
        let receipt = deletion.receipt();
        match operation.target.resource {
            Resource::Plugin => {
                let project_id: u64 = operation
                    .target
                    .project
                    .parse()
                    .map_err(|_| input("invalid ModUs project ID"))?;
                let file_id: u64 = receipt
                    .remote_id
                    .parse()
                    .map_err(|_| protocol("invalid ModUs release file ID"))?;
                self.call(
                    Method::POST,
                    "game/data/author/project/delete",
                    Some(&json!({"projectId": project_id, "fileId": file_id})),
                    None,
                )
                .await?;
                return Ok(());
            }
            Resource::Project => {
                self.call(
                    Method::POST,
                    &format!(
                        "game/data/author/project/delete/project/{}",
                        receipt.remote_id
                    ),
                    None,
                    None,
                )
                .await?;
                return Ok(());
            }
            _ => {}
        }
        let route = match operation.target.resource {
            Resource::Backup => format!("system/user/backup/delete/{}", receipt.remote_id),
            Resource::WeakAura => Community::Import.route(&format!("delete/{}", receipt.remote_id)),
            Resource::Share => Community::Share.route(&format!("delete/{}", receipt.remote_id)),
            _ => {
                return Err(PublishError::Capability(
                    "unsupported ModUs delete resource".into(),
                ));
            }
        };
        self.call(
            Method::DELETE,
            &route,
            None,
            Some(build(&operation.target.project)?),
        )
        .await?;
        Ok(())
    }

    async fn readback_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<Readback, PublishError> {
        if matches!(
            operation.target.resource,
            Resource::Plugin | Resource::Project
        ) {
            let route = if operation.target.resource == Resource::Plugin {
                format!("game/data/author/project/file/detail/{}", receipt.remote_id)
            } else {
                format!("game/data/author/project/detail/{}", receipt.remote_id)
            };
            let raw = http::raw(self.request(Method::GET, &route, None, None)?).await?;
            return Ok(deleted_detail(
                &raw,
                operation.target.resource,
                &receipt.remote_id,
            ));
        }
        let build = build(&operation.target.project)?;
        if let Some(kind) = Community::for_resource(operation.target.resource) {
            let present = self
                .owner_ids(kind, build)
                .await?
                .contains(&receipt.remote_id);
            return Ok(if present {
                Readback::Pending
            } else {
                Readback::Deleted
            });
        }
        if operation.target.resource != Resource::Backup
            || self.backup_ids(build).await?.contains(&receipt.remote_id)
        {
            return Ok(Readback::Pending);
        }
        let raw = http::raw(self.request(
            Method::GET,
            &format!("system/user/backup/detail/{}", receipt.remote_id),
            None,
            Some(build),
        )?)
        .await?;
        Ok(deleted_detail(&raw, Resource::Backup, &receipt.remote_id))
    }
}

fn deleted_detail(raw: &http::RawResponse, resource: Resource, id: &str) -> Readback {
    if raw.status == 404 {
        return Readback::Deleted;
    }
    if (200..300).contains(&raw.status)
        && let Ok(value) = raw.json()
        && value["data"].is_null()
    {
        let msg = value["msg"].as_str().unwrap_or("").trim();
        let missing = match resource {
            Resource::Backup => {
                matches!(
                    msg,
                    "没有备份信息"
                        | "没有备份信息，获取失败"
                        | "没有备份信息,获取失败"
                        | "备份不存在"
                ) || msg.eq_ignore_ascii_case("backup not found")
            }
            Resource::Plugin => {
                msg == "文件不存在"
                    || msg == format!("文件不存在，ID: {id}")
                    || msg == format!("文件不存在,ID: {id}")
                    || msg.eq_ignore_ascii_case("file not found")
            }
            Resource::Project => {
                msg == "项目不存在"
                    || msg == format!("项目不存在，ID: {id}")
                    || msg == format!("项目不存在,ID: {id}")
                    || msg.eq_ignore_ascii_case("project not found")
            }
            _ => false,
        };
        if number(&value["code"]) == Some(404) || (number(&value["code"]) == Some(500) && missing) {
            return Readback::Deleted;
        }
    }
    Readback::Pending
}

fn field_hash(resource: Resource, key: &str, value: &Value) -> String {
    let canonical = match (resource, key) {
        (Resource::Project, "categories") => category_csv(value).map(Value::String),
        (Resource::Project, "license") => match value {
            Value::String(raw) => serde_json::from_str::<Value>(raw).ok(),
            Value::Object(_) => Some(value.clone()),
            _ => None,
        },
        (Resource::Plugin, "type") => ReleaseChannel::parse(value).map(|channel| json!(channel)),
        (Resource::Plugin, "supportedGameVersionsReqs") => {
            version_pairs(value).map(|pairs| json!(pairs))
        }
        (Resource::Plugin, "changelog") if value.is_null() || value.is_string() => {
            let normalized = http::normalize_newlines(value.as_str().unwrap_or(""));
            let text = normalized.trim();
            Some(json!(if text == "<null>" { "" } else { text }))
        }
        (Resource::Share, "excludeWtf") => value
            .as_bool()
            .map(u64::from)
            .or_else(|| number(value).filter(|n| *n <= 1))
            .map(|n| json!(n)),
        (Resource::Share, "backupId") => number(value).map(|n| json!(n)),
        (Resource::WeakAura | Resource::Share, "price") => value.as_f64().and_then(|n| {
            if n.is_finite() && n >= 0.0 && n.fract() == 0.0 && n <= u64::MAX as f64 {
                Some(json!(n as u64))
            } else {
                None
            }
        }),
        _ => value
            .as_str()
            .filter(|text| text.contains('\r'))
            .map(|text| Value::String(http::normalize_newlines(text))),
    };
    http::fingerprint(canonical.as_ref().unwrap_or(value))
}

fn strip_data_uri_prefix(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .map_or(trimmed, |(_, data)| data.trim())
}

fn validate_project_fields(metadata: &Value, action: Action) -> Result<(), PublishError> {
    let Some(map) = metadata.as_object() else {
        return Err(input("ModUs project metadata must be a JSON object"));
    };
    if let Some(images) = map.get("images")
        && !images.is_null()
        && images.as_u64().is_none()
    {
        return Err(input(
            "ModUs project metadata.images must be a non-negative integer (use 0 with logoFile or screenshotBase64sReqs on create)",
        ));
    }
    if let Some(sync_type) = map.get("synchronizationType")
        && !sync_type.is_null()
        && !sync_type.as_u64().is_some_and(|n| (1..=3).contains(&n))
    {
        return Err(input(
            "ModUs project metadata.synchronizationType must be 1 (ModUs), 2 (BigFoot), or 3 (both)",
        ));
    }
    if let Some(license) = map.get("license")
        && !license.is_null()
    {
        match license {
            Value::String(s) if !s.trim().is_empty() => {}
            Value::Object(obj)
                if obj.get("type").is_some_and(non_blank)
                    && obj.keys().all(|k| matches!(k.as_str(), "type" | "content")) => {}
            _ => {
                return Err(input(
                    "ModUs project metadata.license must be a non-blank JSON string or {\"type\": \"MIT\", ...} object",
                ));
            }
        }
    }
    let has_logo_file = map.get("logoFile").is_some_and(|v| !v.is_null());
    let has_reqs = map
        .get("screenshotBase64sReqs")
        .is_some_and(|v| !v.is_null());
    if has_logo_file && action != Action::Create {
        return Err(input(
            "ModUs project metadata.logoFile is supported only on action create",
        ));
    }
    if has_logo_file && has_reqs {
        return Err(input(
            "ModUs project metadata must not set both logoFile and screenshotBase64sReqs",
        ));
    }
    if let Some(path) = map.get("logoFile").filter(|v| !v.is_null()) {
        let Some(raw) = path.as_str() else {
            return Err(input(
                "ModUs project metadata.logoFile must be a file path string",
            ));
        };
        http::read_local_image(raw)?;
    }
    if let Some(reqs) = map.get("screenshotBase64sReqs").filter(|v| !v.is_null()) {
        let Some(obj) = reqs.as_object() else {
            return Err(input(
                "ModUs project metadata.screenshotBase64sReqs must be an object {\"name\": \"logo.png\", \"screenshotBase64s\": \"<raw-base64>\"} (or use logoFile)",
            ));
        };
        if !obj
            .keys()
            .all(|k| matches!(k.as_str(), "name" | "screenshotBase64s"))
            || !obj.get("name").is_some_and(non_blank)
            || !obj
                .get("screenshotBase64s")
                .and_then(Value::as_str)
                .map(strip_data_uri_prefix)
                .is_some_and(|s| !s.is_empty())
        {
            return Err(input(
                "ModUs project metadata.screenshotBase64sReqs requires non-blank \"name\" and \"screenshotBase64s\" fields (or use logoFile)",
            ));
        }
    }
    Ok(())
}

fn extract_modus_rows(value: &Value) -> Vec<Value> {
    if let Some(arr) = value.as_array() {
        return arr.clone();
    }
    if let Some(obj) = value.as_object() {
        for key in ["rows", "list", "items", "records", "data"] {
            if let Some(arr) = obj.get(key).and_then(Value::as_array) {
                return arr.clone();
            }
        }
    }
    Vec::new()
}

fn category_csv(value: &Value) -> Option<String> {
    let ids: BTreeSet<u64> = match value {
        Value::String(csv) if csv.trim().is_empty() => BTreeSet::new(),
        Value::String(csv) => csv
            .split(',')
            .map(|id| id.trim().parse().ok())
            .collect::<Option<_>>()?,
        Value::Array(ids) => ids
            .iter()
            .map(|v| number(v.get("id").unwrap_or(v)))
            .collect::<Option<_>>()?,
        _ => return None,
    };
    Some(
        ids.into_iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(","),
    )
}

fn version_pairs(value: &Value) -> Option<BTreeSet<(&str, &str)>> {
    let mut pairs = BTreeSet::new();
    for item in value.as_array()? {
        let server = item["server"].as_str()?.trim();
        for version in item["gameVersion"].as_str()?.split(',') {
            let version = version.trim();
            if server.is_empty() || version.is_empty() {
                return None;
            }
            pairs.insert((server, version));
        }
    }
    Some(pairs)
}

fn fields_diff(
    resource: Resource,
    action: Action,
    fields: &BTreeMap<String, String>,
    value: &Value,
) -> Vec<String> {
    let mut observed = false;
    let mut mismatched = Vec::new();
    for (key, expected) in fields {
        let alias = match key.as_str() {
            "supportedGameVersionsReqs" => "supportedGameVersions",
            "backupName" => "name",
            _ => key,
        };
        let field = value.get(key).or_else(|| value.get(alias));
        observed |= field.is_some();
        if action != Action::Update
            && field.is_none()
            && matches!(resource, Resource::WeakAura | Resource::Share)
            && matches!(key.as_str(), "contentText" | "platform")
        {
            continue;
        }
        let field = field.or_else(|| {
            (resource == Resource::Plugin && key == "changelog").then_some(&Value::Null)
        });
        let matched = field.is_some_and(|field| {
            field_hash(resource, key, field) == *expected || http::fingerprint(field) == *expected
        });
        if !matched {
            mismatched.push(key.clone());
        }
    }
    if !observed && mismatched.is_empty() {
        mismatched.push("detail".into());
    }
    mismatched
}

fn created_receipt(id: String, before: &BTreeSet<String>) -> Result<Receipt, PublishError> {
    if before.contains(&id) {
        return Err(PublishError::Pending(
            "ModUs returned a pre-existing record ID".into(),
        ));
    }
    Ok(Receipt { remote_id: id })
}

fn new_owner_id(
    now: &BTreeSet<String>,
    before: &BTreeSet<String>,
) -> Result<Receipt, PublishError> {
    let mut delta = now.difference(before);
    match (delta.next(), delta.next()) {
        (Some(id), None) => Ok(Receipt {
            remote_id: id.clone(),
        }),
        _ => Err(PublishError::Pending(
            "ModUs creation awaits a unique new owner record".into(),
        )),
    }
}

fn backup_create_body(
    request: &PublishRequest,
    artifact: Option<&Artifact>,
) -> Result<Value, PublishError> {
    let server = build(&request.target.project)?;
    if request.target.id.is_some() {
        return Err(input("ModUs backup create must not set target.id"));
    }
    let mut fields = Fields::new("ModUs backup create metadata", &request.metadata)
        .required("backupName", "non-blank string", non_blank)
        .optional("serverType", "selected server type", |v| {
            v.as_u64() == Some(server)
        });
    if let Some(file) = artifact {
        if !serde_json::from_slice::<Value>(file.bytes()).is_ok_and(|manifest| manifest.is_object())
        {
            return Err(input("ModUs backup artifact must be a JSON manifest"));
        }
    } else {
        fields = fields.required("manifestPath", "registered manifest object key", non_blank);
    }
    for key in [
        "knownAddonsNum",
        "fontNum",
        "materialNum",
        "modifiedNum",
        "unknownAddonsNum",
        "wtfNum",
        "fileSize",
    ] {
        fields = fields.optional(key, "non-negative integer", integer);
    }
    for key in [
        "knownAddons",
        "modifiedCosInfo",
        "unknownAddons",
        "materialCosInfo",
        "wtfAccounts",
        "fonts",
    ] {
        fields = fields.optional(key, "JSON text", |v| {
            v.as_str()
                .is_some_and(|s| serde_json::from_str::<Value>(s).is_ok())
        });
    }
    fields.deny_unknown().finish()?;
    let mut body = request.metadata.clone();
    body["serverType"] = json!(server);
    Ok(body)
}

fn game_version(value: &Value) -> bool {
    value.as_object().is_some_and(|fields| {
        fields.len() == 2
            && fields.get("server").is_some_and(non_blank)
            && fields
                .get("gameVersion")
                .and_then(Value::as_str)
                .is_some_and(|versions| {
                    versions
                        .split(',')
                        .all(|version| !version.trim().is_empty())
                })
    })
}

fn rows(value: &Value) -> Result<&Vec<Value>, PublishError> {
    value
        .as_array()
        .or_else(|| {
            ["rows", "list", "records", "data"]
                .into_iter()
                .find_map(|key| value[key].as_array())
        })
        .ok_or_else(|| protocol("ModUs response omitted the list"))
}

fn record_id(value: &Value, keys: &[&str]) -> Result<String, PublishError> {
    keys.iter()
        .find_map(|key| identifier(&value[*key]))
        .or_else(|| identifier(value))
        .filter(|id| positive(id))
        .ok_or_else(|| protocol("ModUs record omitted its identity"))
}

fn build(value: &str) -> Result<u64, PublishError> {
    value
        .parse::<u64>()
        .ok()
        .filter(|build| *build <= 5 && build.to_string() == value)
        .ok_or_else(|| input("ModUs target.project must be the build number 0-5"))
}

fn inspect_zip(artifact: &Artifact) -> Result<ZipMetadata, PublishError> {
    if artifact.bytes().len() > MAX_ZIP_BYTES {
        return Err(input("ModUs ZIP exceeds 200 MiB"));
    }
    let missing_toc = || {
        input(
            "ModUs ZIP is missing a .toc file; include <Addon>/<Addon>.toc with a numeric '## Interface:' line",
        )
    };
    let archive_error =
        |err: zip::result::ZipError| input(&format!("invalid ModUs ZIP archive: {err}"));
    let mut zip = zip::ZipArchive::new(Cursor::new(artifact.bytes())).map_err(archive_error)?;
    if zip.is_empty() {
        return Err(missing_toc());
    }
    archive::check_entries(artifact.bytes(), &mut zip)
        .map_err(|err| input(&format!("invalid ModUs ZIP archive: {err}")))?;
    let mut base_tocs = BTreeSet::new();
    let mut versions = BTreeMap::new();
    let mut groups: BTreeMap<String, BTreeSet<u32>> = BTreeMap::new();
    let mut unzip_size = 0u64;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(archive_error)?;
        unzip_size = unzip_size
            .checked_add(entry.size())
            .ok_or_else(|| input("invalid ModUs ZIP archive: uncompressed size overflow"))?;
        let name = entry.name().to_ascii_lowercase();
        let Some((folder, filename)) = name.split_once('/') else {
            continue;
        };
        let base_toc = filename.strip_suffix(".toc") == Some(folder);
        if entry.is_dir() || filename.contains('/') || !filename.ends_with(".toc") {
            continue;
        }
        if base_toc {
            base_tocs.insert(folder.to_owned());
        }
        let entry_name = entry.name().to_owned();
        let invalid_interface = || {
            input(&format!(
                "ModUs ZIP .toc '{entry_name}' is missing a valid numeric '## Interface:' line"
            ))
        };
        let mut raw = Vec::new();
        entry
            .take(1024 * 1024 + 1)
            .read_to_end(&mut raw)
            .map_err(|err| input(&format!("invalid ModUs ZIP archive: {entry_name}: {err}")))?;
        if raw.len() > 1024 * 1024 {
            return Err(input(&format!(
                "ModUs ZIP .toc '{entry_name}' exceeds 1 MiB"
            )));
        }
        let group = folder.to_owned();
        let validate_interface = base_toc || flavor_group(filename) == folder;
        let mut version = None;
        let mut codes = BTreeSet::new();
        for line in String::from_utf8_lossy(&raw)
            .trim_start_matches('\u{feff}')
            .lines()
        {
            let Some((key, values)) = line
                .trim()
                .strip_prefix("##")
                .and_then(|line| line.split_once(':'))
            else {
                continue;
            };
            if key.trim().eq_ignore_ascii_case("Version")
                && version.is_none()
                && !values.trim().is_empty()
            {
                version = Some(values.trim().to_owned());
            }
            if validate_interface && key.trim().eq_ignore_ascii_case("Interface") {
                for code in values
                    .split(|ch: char| ch.is_ascii_whitespace() || matches!(ch, ',' | ';'))
                    .filter(|value| !value.is_empty())
                {
                    if !positive(code) {
                        return Err(invalid_interface());
                    }
                    codes.insert(code.parse::<u32>().map_err(|_| invalid_interface())?);
                }
            }
        }
        if let Some(version) = version {
            let priority = if base_toc {
                0
            } else if filename == format!("{folder}_mainline.toc") {
                1
            } else if filename == format!("{folder}_standard.toc") {
                2
            } else {
                3
            };
            versions.insert((folder.to_owned(), priority, filename.to_owned()), version);
        }
        if !validate_interface {
            continue;
        }
        if codes.is_empty() {
            return Err(invalid_interface());
        }
        groups.entry(group).or_default().extend(codes);
    }
    if groups.keys().any(|folder| !base_tocs.contains(folder)) {
        return Err(missing_toc());
    }
    let expected = groups.values().next().ok_or_else(missing_toc)?;
    if groups.values().any(|codes| codes != expected) {
        return Err(input("ModUs add-on TOC Interface unions disagree"));
    }
    Ok(ZipMetadata {
        toc_version: versions
            .into_iter()
            .find(|((folder, _, _), _)| base_tocs.contains(folder))
            .map(|(_, version)| version)
            .unwrap_or_default(),
        unzip_size,
    })
}

fn flavor_group(name: &str) -> String {
    let stem = name.strip_suffix(".toc").unwrap_or(name);
    if let Some((base, flavor)) = stem.rsplit_once('_')
        && matches!(
            flavor,
            "mainline"
                | "standard"
                | "vanilla"
                | "classic"
                | "bcc"
                | "tbc"
                | "wrath"
                | "cata"
                | "mists"
        )
    {
        return base.to_owned();
    }
    stem.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Response, Server};
    use crate::{PlanMode, PublishEngine, Run, State, Target};
    use std::sync::Mutex;
    use tempfile::tempdir;

    fn client(server: &Server) -> Modus {
        Modus::with_endpoint("41", Some("device"), &server.url, || Ok("session".into())).unwrap()
    }

    fn request(resource: Resource, action: Action, metadata: Value) -> PublishRequest {
        PublishRequest {
            platform: PlatformId::Modus,
            op_id: "fixture".into(),
            action,
            metadata,
            target: Target {
                resource,
                project: if resource == Resource::Plugin {
                    "200000023"
                } else {
                    "5"
                }
                .into(),
                id: (action == Action::Update).then(|| "81".into()),
            },
            artifact: None,
            backup_output: None,
        }
    }

    fn ok(data: Value) -> Response {
        Response::json(200, json!({"code": 200, "data": data}))
    }

    fn zip(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, toc) in entries {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(toc.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn toc_uses_version_in_creator_preference_order() {
        let base = "## Interface: 11200\n";
        let version = |bytes| {
            inspect_zip(&Artifact {
                name: "A.zip".into(),
                path: PathBuf::new(),
                bytes,
            })
            .unwrap()
            .toc_version
        };
        for (selected, expected) in [
            ([true, true, true, true], "base"),
            ([false, true, true, true], "main"),
            ([false, false, true, true], "std"),
            ([false, false, false, true], "other"),
            ([false, false, false, false], ""),
        ] {
            let mut entries = Vec::new();
            for ((name, label), enabled) in [
                ("A/A.toc", "base"),
                ("A/a_Mainline.toc", "main"),
                ("A/a_Standard.toc", "std"),
                ("A/b.toc", "other"),
            ]
            .into_iter()
            .zip(selected)
            {
                entries.push((
                    name,
                    if enabled {
                        format!("{base}## vErSiOn: {label}\n## Version: second")
                    } else {
                        base.into()
                    },
                ));
            }
            entries.reverse();
            let members: Vec<_> = entries
                .iter()
                .map(|(name, contents)| (*name, contents.as_str()))
                .collect();
            assert_eq!(version(zip(&members)), expected);
        }
    }

    #[tokio::test]
    async fn releases_upload_bytes_before_metadata_and_verify_semantic_readback() {
        for (action, input, channel) in [
            (Action::Upload, json!(1), "Release"),
            (Action::Update, json!("bEtA"), "Beta"),
            (Action::Upload, json!("alpha"), "Alpha"),
        ] {
            let bytes = zip(&[("A/A.toc", "## Interface: 120105\n## Version: build-7")]);
            let archive = bytes.clone();
            let register = if action == Action::Update {
                "file/update"
            } else {
                "upload"
            };
            let server = Server::start(move |req, base| {
                let route = req.path.strip_prefix("/api/game/data/author/project/").unwrap_or(&req.path);
                if req.path.starts_with("/api") {
                    assert_eq!(req.headers["authorization"], "session");
                    assert_eq!(req.headers["x-device-id"], "device");
                }
                match route {
                    "fileId/200000023" => ok(json!(81)),
                    "file/upload/signature/200000023/81" => ok(json!({"signedUrl": format!("{base}/object?grant=x")})),
                    "/object?grant=x" => {
                        assert_eq!(req.method, "PUT");
                        assert_eq!(req.headers["content-type"], "application/zip");
                        assert_eq!(req.headers["content-length"], archive.len().to_string());
                        for key in ["authorization","cookie","x-device-id"] { assert!(!req.headers.contains_key(key)); }
                        assert_eq!(req.body, archive);
                        Response::bytes(200, vec![])
                    }
                    p if p == register => {
                        assert_eq!(req.method, "POST");
                        let obj: Value = serde_json::from_slice(&req.body).unwrap();
                        assert_eq!(obj["type"], channel);
                        assert_eq!(obj.get("fileId"), (action == Action::Update).then_some(&json!(81)));
                        assert_eq!(obj["tocVersion"], "build-7");
                        assert_eq!(obj["path"], "modus/wow/addons/200000023/files/81.zip");
                        ok(Value::Null)
                    }
                    "file/detail/81" => ok(json!({"fileId":"81", "projectId":200000023, "path":format!("{base}/object"), "version":"v", "type":channel.to_ascii_lowercase(),
                        "supportedGameVersionsReqs":[{"server":"wow_retail","gameVersion":"2, 1"},{"server":"wow_forever","gameVersion":"1"}]})),
                    "/object" => Response::bytes(200,archive.clone()),
                    _ => panic!("unexpected request {route}"),
                }
            }).await;
            let client = client(&server);
            let dir = tempdir().unwrap();
            let engine = PublishEngine::new(&client, &dir.path().join("journal"), &[]).unwrap();
            let mut req = request(
                Resource::Plugin,
                action,
                json!({"version":"v","type":input,"supportedGameVersionsReqs":[
                {"server":"wow_forever","gameVersion":"1"},{"server":"wow_retail","gameVersion":"1,2"}]}),
            );
            let file = dir.path().join("A.zip");
            std::fs::write(&file, &bytes).unwrap();
            req.artifact = Some(file);
            let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execution")
            };
            assert_eq!(outcome.operation.state, State::Verified);
            engine.resume("fixture").await.unwrap();
            let calls = server.calls();
            let mut expected = Vec::new();
            if action == Action::Upload {
                expected.push("fileId/200000023");
            }
            expected.extend([
                "file/upload/signature/200000023/81",
                "/object?grant=x",
                register,
                "file/detail/81",
                "/object",
            ]);
            assert_eq!(
                calls
                    .iter()
                    .map(|r| r.path.trim_start_matches("/api/game/data/author/project/"))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn legacy_channel_codes_only_serialize_as_names() {
        for (input, name) in [
            (json!(1), "Release"),
            (json!(2), "Beta"),
            (json!(3), "Alpha"),
            (json!("ReLEase"), "Release"),
        ] {
            assert_eq!(
                json!(serde_json::from_value::<ReleaseChannel>(input).unwrap()),
                name
            );
        }
        for input in [json!(0), json!(4), json!("1"), json!("nightly")] {
            assert!(serde_json::from_value::<ReleaseChannel>(input).is_err());
        }
    }

    #[tokio::test]
    async fn project_warnings_are_route_specific_and_transport_precedes_business_code() {
        let server = Server::start(|request, _| {
            let obj: Value = serde_json::from_slice(&request.body).unwrap();
            Response::json(
                obj["http"].as_u64().unwrap() as u16,
                json!({"code":obj["code"],"data":77}),
            )
        })
        .await;
        let client = client(&server);
        for path in [
            "game/data/author/project/release",
            "game/data/author/project/update",
            "game/data/author/project/upload",
        ] {
            for code in [200, 250, 251, 0, 401, 1001] {
                let value = client
                    .call(
                        Method::POST,
                        path,
                        Some(&json!({"http":200,"code":code})),
                        None,
                    )
                    .await;
                match code {
                    401 => assert!(matches!(value, Err(PublishError::Capability(_)))),
                    200 => assert_eq!(value.unwrap(), 77),
                    250 | 251 if !path.ends_with("/upload") => assert_eq!(value.unwrap(), 77),
                    _ => assert!(matches!(value, Err(PublishError::Rejected(_)))),
                }
            }
            let value = client
                .call(
                    Method::POST,
                    path,
                    Some(&json!({"http":403,"code":200})),
                    None,
                )
                .await;
            assert!(matches!(value, Err(PublishError::Rejected(_))));
        }
    }

    #[tokio::test]
    async fn all_flavors_are_scanned_even_for_null_data_and_root_rows() {
        let server = Server::start(|req, _| {
            let build: u64 = req.headers["x-server-type"].parse().unwrap();
            if req.path.ends_with("/share/list") {
                let obj: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(obj["server"], build);
                let rows = if build == 5 {
                    vec![json!({"id":15})]
                } else {
                    vec![]
                };
                Response::json(
                    200,
                    json!({"code":200,"data":null,"rows":rows,"total":rows.len()}),
                )
            } else {
                assert!(req.path.ends_with("/share/detail"));
                assert_eq!(build, 5);
                ok(json!([{"id":15,"backupId":71}]))
            }
        })
        .await;
        assert_eq!(build("5").unwrap(), 5);
        assert!(build("6").is_err());
        assert!(matches!(
            client(&server).backup_references("71").await,
            Err(PublishError::Rejected(_))
        ));
        assert_eq!(
            server
                .calls()
                .iter()
                .map(|r| r.headers["x-server-type"].as_str())
                .collect::<Vec<_>>(),
            ["0", "1", "2", "3", "4", "5", "5"]
        );
    }

    #[tokio::test]
    async fn wow_builds_loads_config_value_by_key() {
        let server = Server::start(|req,_| {
            assert_eq!(req.path,"/api/game/data/config/detail");
            assert_eq!(req.method,"POST");
            assert_eq!(serde_json::from_slice::<Value>(&req.body).unwrap(),json!({"keys":["wow_builds"]}));
            ok(json!([{"key":"wow_builds","value":json!({"wow_forever":{"order":4,"code":5,"versions":["1.2"]}}).to_string()}]))
        }).await;
        assert_eq!(
            client(&server).wow_builds().await.unwrap()["wow_forever"].code,
            5
        );
    }

    #[tokio::test]
    async fn qr_generate_poll_and_verify_binds_the_author_to_the_session() {
        let server = Server::start(|req,_| {
            if req.path.ends_with("/getInfo") {
                assert_eq!(req.headers["authorization"],"bEaReR token");
                assert_eq!(req.headers["x-device-id"],"device");
                return Response::json(200, json!({"code":200,"roles":["AdMiN"],"data":{"user":{"userId":41,"nickName":"Lychee"}}}));
            }
            assert!(!req.headers.contains_key("authorization"));
            match req.path.rsplit('/').next().unwrap() {
                "generate" => { assert_eq!(req.method,"POST"); assert!(req.body.is_empty()); ok(json!({"scene":"one","qrCodeImage":"AQID"})) }
                "one" => ok(json!({"status":"CONFIRMED","token":"bEaReR token"})),
                "scanned" => ok(json!({"status":"SCANNED","token":"discard"})),
                "expired" => ok(json!({"status":"EXPIRED","token":"discard"})),
                "pending" => ok(json!({"status":"PENDING","token":"discard"})),
                "missing" => ok(json!({"status":"CONFIRMED","token":" "})),
                other => panic!("unexpected scene {other}"),
            }
        }).await;
        let auth = ModusQrAuth::with_endpoint(&server.url).unwrap();
        let qr = auth.start_qr().await.unwrap();
        assert_eq!(qr.qr_code_image_base64, "AQID");
        let (status, token) = auth.poll_qr(&qr.scene).await.unwrap();
        assert_eq!(status, QrPollState::Confirmed);
        let verified = auth
            .verify_session(&token.unwrap(), Some("device"))
            .await
            .unwrap();
        assert_eq!(
            verified,
            StoredSession::Modus {
                user_id: "41".into(),
                token: "bEaReR token".into(),
                device_id: Some("device".into()),
                expire_at: None,
                author_name: Some("Lychee".into())
            }
        );
        assert_eq!(
            auth.poll_qr("scanned").await.unwrap(),
            (QrPollState::Scanned, None)
        );
        assert_eq!(
            auth.poll_qr("pending").await.unwrap(),
            (QrPollState::Waiting, None)
        );
        assert!(matches!(
            auth.poll_qr("expired").await.unwrap(),
            (QrPollState::Expired { .. }, None)
        ));
        assert!(auth.poll_qr("missing").await.is_err());
    }

    #[tokio::test]
    async fn unprivileged_qr_session_is_refused() {
        let server = Server::start(|req, _| {
            assert_eq!(req.headers["authorization"], "Bearer token");
            ok(json!({"userId":14,"isAuthor":false,"roles":["reader"]}))
        })
        .await;
        let auth = ModusAuthClient::with_endpoint(&server.url).unwrap();
        assert!(matches!(
            auth.verify_session("token", None).await,
            Err(PublishError::Capability(_))
        ));
    }

    #[test]
    fn desktop_tokens_are_verbatim_and_creator_tokens_use_bearer_auth() {
        for (device, token, expected) in [
            (Some("device"), "opaque", "opaque"),
            (Some("device"), "Bearer explicit", "Bearer explicit"),
            (None, "opaque", "Bearer opaque"),
            (None, "Bearer explicit", "Bearer explicit"),
        ] {
            let client =
                Modus::with_endpoint("42", device, "http://127.0.0.1:9", move || Ok(token.into()))
                    .unwrap();
            let request = client
                .request(Method::GET, "route", None, None)
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(request.headers()[AUTHORIZATION], expected);
        }
    }

    #[test]
    fn share_create_sends_numeric_backup_id_and_platform_sync_default() {
        for (platform, explicit, expected) in [(1, None, 1), (3, None, 3), (3, Some(2), 2)] {
            let mut req = request(
                Resource::Share,
                Action::Create,
                json!({"title":"Share","platform":platform,"backupId":"81"}),
            );
            if let Some(value) = explicit {
                req.metadata["synchronizationType"] = json!(value);
            }
            let (_, _, body) = Community::Share.body(&req, None).unwrap();
            assert_eq!(body["backupId"], 81);
            assert_eq!(body["synchronizationType"], expected);
        }
    }

    #[tokio::test]
    async fn project_categories_round_trip_as_a_set_of_ids() {
        let server = Server::start(|r, _| match r.path.as_str() {
            "/api/game/data/author/project/update" => {
                let body: Value = serde_json::from_slice(&r.body).unwrap();
                assert_eq!(body["categories"], "1,2");
                ok(Value::Null)
            }
            "/api/game/data/author/project/detail/200000081" => {
                ok(json!({"projectId":200000081,"categories":[{"id":2},{"id":1}]}))
            }
            route => panic!("unexpected route {route}"),
        })
        .await;
        let client = client(&server);
        for categories in [json!("2,1,2"), json!([2, 1]), json!([{"id":2},{"id":1}])] {
            let dir = tempdir().unwrap();
            let engine = PublishEngine::new(&client, dir.path(), &[]).unwrap();
            let mut req = request(
                Resource::Project,
                Action::Update,
                json!({"categories":categories}),
            );
            req.target.id = Some("200000081".into());
            let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execution")
            };
            assert_eq!(out.operation.state, State::Verified);
        }
    }

    #[tokio::test]
    async fn community_create_update_readback_and_delete_use_owner_identities() {
        for (resource, acknowledgement) in [
            (Resource::WeakAura, Value::Null),
            (Resource::WeakAura, json!("ok")),
            (Resource::WeakAura, json!(0)),
            (Resource::Share, json!("display-code")),
        ] {
            let record = Mutex::new(None::<Value>);
            let server = Server::start(move |r, _| {
                let name = if resource == Resource::Share {
                    "share"
                } else {
                    "import"
                };
                let suffix = r
                    .path
                    .strip_prefix(&format!("/api/system/user/{name}/"))
                    .unwrap();
                assert_eq!(r.headers["x-server-type"], "5");
                let mut record = record.lock().unwrap();
                match suffix {
                    "list" => {
                        let body: Value = serde_json::from_slice(&r.body).unwrap();
                        assert_eq!(body["mine"], true);
                        let list: Vec<_> = record.iter().collect();
                        Response::json(200, json!({"code":200,"total":list.len(),"data":list}))
                    }
                    "detail" => {
                        let selected: Value = serde_json::from_slice(&r.body).unwrap();
                        let key = if name == "share" {
                            "shareIds"
                        } else {
                            "importIds"
                        };
                        assert_eq!(selected[key], json!(["item-81"]));
                        ok(json!(record.iter().collect::<Vec<_>>()))
                    }
                    "create" => {
                        assert_eq!(r.method, "POST");
                        let mut body: Value = serde_json::from_slice(&r.body).unwrap();
                        assert_eq!(body["platform"], 1);
                        if resource == Resource::Share {
                            assert_eq!(body["excludeWtf"], 1);
                        } else {
                            assert_eq!(body["codeText"], "!WA:fixture");
                        }
                        body["id"] = json!("item-81");
                        *record = Some(body);
                        ok(acknowledgement.clone())
                    }
                    "version/publish" | "update" => {
                        let body: Value = serde_json::from_slice(&r.body).unwrap();
                        if resource == Resource::Share {
                            assert_eq!(r.method, "PUT");
                            assert_eq!(body["id"], "item-81");
                            assert!(body.get("excludeWtf").is_none());
                            assert!(body.get("platform").is_none());
                            assert_eq!(record.as_ref().unwrap()["excludeWtf"], 1);
                        } else {
                            assert_eq!(r.method, "POST");
                            assert_eq!(body["importId"], "item-81");
                            assert_eq!(body["codeText"], "!WA:new");
                            assert!(body.get("changelog").is_none());
                        }
                        record
                            .as_mut()
                            .unwrap()
                            .as_object_mut()
                            .unwrap()
                            .extend(body.as_object().unwrap().clone());
                        ok(Value::Null)
                    }
                    "delete/item-81" => {
                        assert_eq!(r.method, "DELETE");
                        *record = None;
                        ok(Value::Null)
                    }
                    _ => panic!("unexpected route {suffix}"),
                }
            })
            .await;
            let create = if resource == Resource::Share {
                json!({"title":"My share","backupId":19,"excludeWtf":true})
            } else {
                json!({"title":"My import","codeText":"!WA:fixture","version":"1"})
            };
            let client = client(&server);
            let dir = tempdir().unwrap();
            let engine = PublishEngine::new(&client, &dir.path().join("journal"), &[]).unwrap();
            let req = request(resource, Action::Create, create);
            let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execution")
            };
            assert_eq!(outcome.operation.state, State::Verified);
            assert_eq!(outcome.receipt.unwrap().remote_id, "item-81");
            let edit = if resource == Resource::Share {
                json!({"isPublic":0})
            } else {
                json!({"codeText":"  !WA:new ","version":"2","changelog":" "})
            };
            let mut req = request(resource, Action::Update, edit);
            req.op_id = "edit".into();
            req.target.id = Some("item-81".into());
            let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execution")
            };
            assert_eq!(outcome.operation.state, State::Verified);
            assert_eq!(
                engine.delete("edit").await.unwrap().operation.state,
                State::Deleted
            );
        }
    }

    #[tokio::test]
    async fn server_issued_backup_grant_registers_the_manifest_before_creating_backup() {
        let server = Server::start(|req,base| {
            let url = url::Url::parse(&format!("{base}{}",req.path)).unwrap();
            match url.path() {
                "/api/game/data/file/getSignature" => {
                    let query: BTreeMap<_, _> = url.query_pairs().collect();
                    assert_eq!(req.method,"POST");
                    assert_eq!(query["fileName"],"manifest.json");
                    assert_eq!(query["fileType"],"2");
                    assert_eq!(query["sign"],backup_upload_sign("41","manifest.json"));
                    ok(json!({"signedUrl":format!("{base}/put?grant=issued"),"key":"manifest-key"}))
                }
                "/api/system/user/backup/list" => Response::json(200,json!({"code":200,"data":null,"total":0,"rows":[]})),
                "/put" => {
                    assert_eq!(req.method,"PUT");
                    assert_eq!(req.headers["content-type"],"application/octet-stream");
                    assert!(!req.headers.contains_key("authorization"));
                    assert_eq!(req.body,b"{}");
                    Response::bytes(200,vec![]).header("ETag","\"object-etag\"".into())
                }
                "/api/game/data/file/upload/data/storage" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    assert_eq!(body["cosStoreUrl"],"manifest-key");
                    assert_eq!(body["md5"],"99914b932bd37a50b983c5e7c90ae93b");
                    assert_eq!(body["fileType"],2);
                    assert_eq!(body["fileSize"],2);
                    ok(Value::Null)
                }
                "/api/system/user/backup/create" => {
                    assert_eq!(req.headers["x-server-type"],"5");
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    assert_eq!(body["manifestPath"],"manifest-key");
                    assert_eq!(body["serverType"],5);
                    ok(json!({"backupId":102}))
                }
                "/api/system/user/backup/detail/102" => ok(json!({"id":102,"serverType":5,"backupName":"my backup","manifestPath":format!("{base}/manifest-key")})),
                "/manifest-key" => Response::bytes(200,b"{}".to_vec()),
                p => panic!("unexpected backup route {p}"),
            }
        }).await;
        let client = client(&server);
        let dir = tempdir().unwrap();
        let engine = PublishEngine::new(&client, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(
            Resource::Backup,
            Action::Upload,
            json!({"backupName":"my backup"}),
        );
        let file = dir.path().join("manifest.json");
        std::fs::write(&file, b"{}").unwrap();
        req.artifact = Some(file);
        let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execution")
        };
        assert_eq!(outcome.operation.state, State::Verified);
        assert_eq!(
            server
                .calls()
                .iter()
                .map(|r| r.path.split('?').next().unwrap())
                .collect::<Vec<_>>(),
            [
                "/api/system/user/backup/list",
                "/api/game/data/file/getSignature",
                "/put",
                "/api/game/data/file/upload/data/storage",
                "/api/system/user/backup/create",
                "/api/system/user/backup/detail/102",
                "/manifest-key"
            ]
        );
    }

    #[tokio::test]
    async fn conflicting_share_totals_cannot_prove_zero_references() {
        let server = Server::start(|r, _| {
            assert_eq!(r.path, "/api/system/user/share/list");
            Response::json(
                200,
                json!({"code":200,"total":1,"data":{"rows":[],"total":0}}),
            )
        })
        .await;
        assert!(matches!(
            client(&server).backup_references("81").await,
            Err(PublishError::Protocol(_))
        ));
    }

    #[tokio::test]
    async fn stale_create_receipt_and_unobserved_share_update_stay_pending() {
        let server = Server::start(|r, _| match r.path.as_str() {
            "/api/system/user/share/detail" => {
                ok(json!([{"id":"81","backupId":19,"title":"same"}]))
            }
            "/api/system/user/share/list" => ok(json!({"rows":[{"id":"81"}],"total":1})),
            "/api/system/user/share/create" => ok(json!({"id":"81"})),
            route => panic!("unexpected request {route}"),
        })
        .await;
        let c = client(&server);
        let dir = tempdir().unwrap();
        let engine = PublishEngine::new(&c, &dir.path().join("journal"), &[]).unwrap();
        let receipt = Receipt {
            remote_id: "81".into(),
        };
        let req = request(
            Resource::Share,
            Action::Create,
            json!({"title":"same","backupId":19}),
        );
        let Run::Plan(mut plan) = engine.run(PlanMode::Plan, &req).await.unwrap() else {
            panic!("expected plan")
        };
        let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(outcome.operation.state, State::Unknown);
        assert!(outcome.receipt.is_none());
        assert_eq!(
            engine.resume(&req.op_id).await.unwrap().operation.state,
            State::Unknown
        );
        plan.operation.baseline = Some(vec!["81".into()]);
        assert_eq!(
            c.readback(&plan.operation, Some(&receipt)).await.unwrap(),
            Readback::Pending
        );
        let mut req = request(
            Resource::Share,
            Action::Update,
            json!({"contentText":"changed"}),
        );
        req.target.id = Some("81".into());
        let Run::Plan(plan) = engine.run(PlanMode::Plan, &req).await.unwrap() else {
            panic!("expected plan")
        };
        assert_eq!(
            c.readback(&plan.operation, Some(&receipt)).await.unwrap(),
            Readback::Pending
        );
    }

    #[test]
    fn forbidden_or_unrelated_detail_failures_cannot_settle_deletion() {
        for resource in [Resource::Project, Resource::Plugin, Resource::Backup] {
            for (status, code, msg) in [
                (403, 404, ""),
                (200, 403, ""),
                (200, 500, "index not found"),
                (200, 500, "配置不存在"),
            ] {
                let raw = http::RawResponse {
                    status,
                    rotated_cookies: vec![],
                    set_cookie_headers: vec![],
                    content_type: None,
                    retry_after: None,
                    request_id: None,
                    www_authenticate: None,
                    body: json!({"code":code,"msg":msg,"data":null})
                        .to_string()
                        .into_bytes(),
                };
                assert_eq!(deleted_detail(&raw, resource, "81"), Readback::Pending);
            }
        }
    }

    #[tokio::test]
    async fn metadata_only_update_waits_for_commit_and_recovers_missing_parent_from_project_list() {
        use std::time::Duration;

        let server = Server::start(|req, _| {
            match req
                .path
                .strip_prefix("/api/game/data/author/project/")
                .unwrap()
            {
                "file/update" => {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&req.body).unwrap(),
                        json!({"projectId":200000023, "fileId":81, "changelog":"<null>"})
                    );
                    ok(Value::Null).delayed(Duration::from_millis(150))
                }
                "file/detail/81" => ok(json!({"fileId":81, "changelog":null})),
                "file/list" => {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&req.body).unwrap()["projectId"],
                        200000023
                    );
                    ok(json!({"list":[{"fileId":81}],"total":1}))
                }
                p => panic!("unexpected metadata edit route {p}"),
            }
        })
        .await;
        let c = client(&server);
        let dir = tempdir().unwrap();
        let engine = PublishEngine::new(&c, &dir.path().join("journal"), &[]).unwrap();
        let req = request(Resource::Plugin, Action::Update, json!({"changelog":" "}));
        let update = engine.run(PlanMode::Execute, &req);
        tokio::pin!(update);
        tokio::select! {
            result = &mut update => panic!("metadata edit completed before status check: {result:?}"),
            () = async {
                while server.calls().is_empty() { tokio::task::yield_now().await; }
            } => {}
        }
        assert_eq!(
            engine.status("fixture").await.unwrap().operation.state,
            State::Submitted
        );
        let Run::Execute(outcome) = update.await.unwrap() else {
            panic!("expected execution")
        };
        assert_eq!(outcome.operation.state, State::Verified);
        assert_eq!(server.calls().len(), 3);
    }

    #[tokio::test]
    async fn uncertain_update_put_recovers_from_saved_receipt_or_original_target() {
        let bytes = crate::fixture::archive();
        let uploaded = bytes.clone();
        let server = Server::start(move |req, base| match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/api/game/data/author/project/file/upload/signature/200000023/81") => ok(json!({"signedUrl":format!("{base}/object")})),
            ("PUT", "/object") => Response::bytes(503, Vec::new()),
            ("GET", "/api/game/data/author/project/file/detail/81") => ok(json!({"fileId":81,"projectId":200000023,"version":"v","path":format!("{base}/object")})),
            ("GET", "/object") => Response::bytes(200, uploaded.clone()),
            route => panic!("unexpected route {route:?}"),
        }).await;
        let client = client(&server);
        let dir = tempdir().unwrap();
        let engine = PublishEngine::new(&client, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(Resource::Plugin, Action::Update, json!({"version":"v"}));
        let file = dir.path().join("a.zip");
        std::fs::write(&file, bytes).unwrap();
        req.artifact = Some(file);
        let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execution")
        };
        assert_eq!(out.operation.state, State::Unknown);
        let receipt = out.receipt.unwrap();
        assert_eq!(receipt.remote_id, "81");
        assert_eq!(
            client.readback(&out.operation, None).await.unwrap(),
            Readback::Verified(receipt)
        );
        assert_eq!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        assert_eq!(server.count("PUT", "/object"), 1);
    }

    #[tokio::test]
    async fn failed_storage_put_stops_before_release_registration_and_never_replays() {
        let server = Server::start(|req, base| match req.path.as_str() {
            "/api/game/data/author/project/fileId/200000023" => ok(json!(81)),
            "/api/game/data/author/project/file/upload/signature/200000023/81" => {
                ok(json!({"signedUrl": format!("{base}/object")}))
            }
            "/object" => Response::bytes(403, vec![]),
            p => panic!("unexpected route {p}"),
        })
        .await;
        let c = client(&server);
        let dir = tempdir().unwrap();
        let engine = PublishEngine::new(&c, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(
            Resource::Plugin,
            Action::Upload,
            json!({"type":1,"version":"v","supportedGameVersionsReqs":[{"server":"wow_forever","gameVersion":"1"}]}),
        );
        let file = dir.path().join("a.zip");
        std::fs::write(&file, crate::fixture::archive()).unwrap();
        req.artifact = Some(file);
        let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execution")
        };
        assert_eq!(outcome.operation.state, State::Rejected);
        assert_eq!(
            engine.resume("fixture").await.unwrap().operation.state,
            State::Rejected
        );
        assert_eq!(server.count("PUT", "/object"), 1);
        assert_eq!(server.calls().len(), 3);
    }

    #[tokio::test]
    async fn live_modus_price_float_write_only_fields_and_ruoyi_500_delete_readback() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let proj_deleted = Arc::new(AtomicBool::new(false));
        let pdel = proj_deleted.clone();
        let file_deleted = Arc::new(AtomicBool::new(false));
        let fdel = file_deleted.clone();
        let server = Server::start(
            move |req, _| match (req.method.as_str(), req.path.as_str()) {
                ("POST", "/api/game/data/author/project/delete/project/200000078") => {
                    pdel.store(true, Ordering::SeqCst);
                    ok(Value::Null)
                }
                ("GET", "/api/game/data/author/project/detail/200000078") => {
                    if pdel.load(Ordering::SeqCst) {
                        Response::json(
                            200,
                            json!({"code": 500, "msg": "项目不存在，ID: 200000078", "data": null}),
                        )
                    } else {
                        ok(json!({"projectId": 200000078, "name": "Demo"}))
                    }
                }
                ("POST", "/api/game/data/author/project/delete") => {
                    fdel.store(true, Ordering::SeqCst);
                    ok(Value::Null)
                }
                ("GET", "/api/game/data/author/project/file/detail/200000420") => {
                    if fdel.load(Ordering::SeqCst) {
                        Response::json(200, json!({"code": 500, "msg": "文件不存在", "data": null}))
                    } else {
                        ok(json!({"fileId": 200000420, "version": "0.0.1"}))
                    }
                }
                ("POST", "/api/system/user/import/detail") => ok(json!([{
                    "id": "0126962713226583",
                    "title": "LiveWA",
                    "price": 0.0,
                    "isPublic": 0,
                    "version": "1.0.0",
                    "codeText": "!WA:2!demo"
                }])),
                route => panic!("unexpected route {route:?}"),
            },
        )
        .await;
        let c = client(&server);
        let dir = tempdir().unwrap();
        let engine = PublishEngine::new(&c, &dir.path().join("journal"), &[]).unwrap();

        let wa_req = PublishRequest {
            op_id: "wa".into(),
            platform: PlatformId::Modus,
            action: Action::Create,
            target: Target {
                project: "0".into(),
                resource: Resource::WeakAura,
                id: None,
            },
            artifact: None,
            backup_output: None,
            metadata: json!({
                "title": "LiveWA",
                "price": 0,
                "isPublic": 0,
                "version": "1.0.0",
                "platform": 1,
                "contentText": "write-only summary",
                "codeText": "!WA:2!demo"
            }),
        };
        let Run::Plan(wa_plan) = engine.run(PlanMode::Plan, &wa_req).await.unwrap() else {
            panic!("expected plan")
        };
        let wa_receipt = Receipt {
            remote_id: "0126962713226583".into(),
        };
        assert_eq!(
            c.readback(&wa_plan.operation, Some(&wa_receipt))
                .await
                .unwrap(),
            Readback::Verified(wa_receipt)
        );

        let proj_req = PublishRequest {
            op_id: "proj".into(),
            platform: PlatformId::Modus,
            action: Action::Create,
            target: Target {
                project: "200000078".into(),
                resource: Resource::Project,
                id: None,
            },
            artifact: None,
            backup_output: None,
            metadata: json!({"name": "Demo"}),
        };
        let Run::Plan(proj_plan) = engine.run(PlanMode::Plan, &proj_req).await.unwrap() else {
            panic!("expected plan")
        };
        let proj_receipt = Receipt {
            remote_id: "200000078".into(),
        };
        c.delete(&crate::Deletion {
            operation: &proj_plan.operation,
            receipt: &proj_receipt,
        })
        .await
        .unwrap();
        assert_eq!(
            c.readback_delete(&proj_plan.operation, &proj_receipt)
                .await
                .unwrap(),
            Readback::Deleted
        );

        let file_req = PublishRequest {
            op_id: "file".into(),
            platform: PlatformId::Modus,
            action: Action::Update,
            target: Target {
                project: "200000078".into(),
                resource: Resource::Plugin,
                id: Some("200000420".into()),
            },
            artifact: None,
            backup_output: None,
            metadata: json!({"version": "0.0.1"}),
        };
        let Run::Plan(file_plan) = engine.run(PlanMode::Plan, &file_req).await.unwrap() else {
            panic!("expected plan")
        };
        let file_receipt = Receipt {
            remote_id: "200000420".into(),
        };
        c.delete(&crate::Deletion {
            operation: &file_plan.operation,
            receipt: &file_receipt,
        })
        .await
        .unwrap();
        assert_eq!(
            c.readback_delete(&file_plan.operation, &file_receipt)
                .await
                .unwrap(),
            Readback::Deleted
        );
    }

    #[tokio::test]
    async fn modus_project_create_supports_logo_file_license_object_and_rejects_bad_images() {
        let dir = tempdir().unwrap();
        let logo_path = dir.path().join("icon.png");
        let logo_bytes = b"\x89PNG\r\n\x1a\nfake-png-bytes";
        std::fs::write(&logo_path, logo_bytes).unwrap();
        let expected_b64 = STANDARD.encode(logo_bytes);
        let seen = std::sync::Arc::new(Mutex::new(None::<Value>));
        let seen_ref = std::sync::Arc::clone(&seen);
        let server = Server::start(move |req, _| match req.path.as_str() {
            "/api/game/data/author/project/release" => {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                *seen_ref.lock().unwrap() = Some(body);
                ok(json!({"projectId": 200000123}))
            }
            "/api/game/data/author/project/detail/200000123" => ok(json!({
                "projectId": 200000123,
                "name": "LycheeGroupForever",
                "summary": "Group finder",
                "categories": [{"id": 1000}],
                "license": "{\"type\":\"MIT\"}",
                "synchronizationType": 1,
                "logo": "https://cdn.modus.cool/logo/200000123.png"
            })),
            "/api/game/data/config/detail" => ok(json!([{
                "key": "wow_builds",
                "value": json!({"wow_forever": {"order": 6, "code": 0, "versions": ["1.60.1"]}}).to_string()
            }])),
            "/api/plugin/list/Categories" => ok(json!([{"id": 1000, "nameCn": "成就"}])),
            "/api/game/data/author/project/list" => {
                ok(json!({"rows": [{"projectId": 200000123, "name": "LycheeGroupForever"}]}))
            }
            route => panic!("unexpected ModUs route: {route}"),
        })
        .await;
        let modus = client(&server);
        let engine = PublishEngine::new(&modus, &dir.path().join("journal"), &[]).unwrap();

        // Reject invalid `images` and array-shaped `screenshotBase64sReqs` locally before network.
        for bad_meta in [
            json!({"name": "Bad", "images": "https://example.org/a.png"}),
            json!({"name": "Bad", "images": []}),
            json!({"name": "Bad", "screenshotBase64sReqs": [{"screenshotBase64": "abc"}]}),
            json!({"name": "Bad", "logoFile": logo_path, "screenshotBase64sReqs": {"name": "a.png", "screenshotBase64s": "abc"}}),
        ] {
            let bad_req = request(Resource::Project, Action::Create, bad_meta);
            assert!(
                matches!(
                    engine.run(PlanMode::Plan, &bad_req).await,
                    Err(PublishError::Input(_))
                ),
                "expected local input validation failure"
            );
        }

        // Valid create with logoFile + license object.
        let req = request(
            Resource::Project,
            Action::Create,
            json!({
                "name": "LycheeGroupForever",
                "summary": "Group finder",
                "categories": [1000],
                "license": {"type": "MIT"},
                "logoFile": logo_path.to_str().unwrap()
            }),
        );
        let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Verified);
        assert_eq!(out.receipt.unwrap().remote_id, "200000123");
        let sent = seen.lock().unwrap().clone().unwrap();
        assert!(sent.get("logoFile").is_none());
        assert_eq!(sent["images"], 0);
        assert_eq!(sent["synchronizationType"], 1);
        assert_eq!(sent["categories"], "1000");
        assert_eq!(sent["license"], "{\"type\":\"MIT\"}");
        assert_eq!(
            sent["screenshotBase64sReqs"],
            json!({"name": "icon.png", "screenshotBase64s": expected_b64})
        );

        let catalog = modus.catalog(None, None).await.unwrap();
        assert_eq!(catalog.platform, PlatformId::Modus);
        assert_eq!(
            catalog.game_versions["wow_forever"]["versions"],
            json!(["1.60.1"])
        );
        assert_eq!(catalog.categories[0]["id"], 1000);
        assert_eq!(catalog.items.len(), 1);
    }
}
