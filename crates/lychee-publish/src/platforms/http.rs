use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::header::{CONTENT_TYPE, HeaderValue, RETRY_AFTER, WWW_AUTHENTICATE};
use reqwest::{Client, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::{Host, Url};

use crate::PublishError;
use crate::platform::valid_id;

pub(super) const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_LOCAL_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub(super) type Credential = Box<dyn Fn() -> Result<String, PublishError> + Send + Sync>;

/// Validated local image file ready for base64 encoding or S3/media upload.
pub(super) struct LocalImage {
    pub file_name: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

pub(super) fn read_local_image(raw_path: &str) -> Result<LocalImage, PublishError> {
    use std::io::Read as _;
    use std::path::Path;

    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(input("image file path must be non-blank"));
    }
    let path = Path::new(trimmed);
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    let mime = match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => {
            return Err(input(
                "local image files must use a .png, .jpg, .jpeg, .gif, or .webp extension",
            ));
        }
    };
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| input("invalid local image file name"))?
        .to_owned();
    let file = std::fs::File::open(path)
        .map_err(|_| input(&format!("cannot open local image file: {trimmed}")))?;
    let meta = file
        .metadata()
        .map_err(|_| input(&format!("cannot inspect local image file: {trimmed}")))?;
    if !meta.is_file() {
        return Err(input(&format!("local image path is not a file: {trimmed}")));
    }
    if meta.len() == 0 || meta.len() > MAX_LOCAL_IMAGE_BYTES as u64 {
        return Err(input(
            "local image file must be non-empty and at most 10 MiB",
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_LOCAL_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| input(&format!("cannot read local image file: {trimmed}")))?;
    if bytes.is_empty() || bytes.len() > MAX_LOCAL_IMAGE_BYTES {
        return Err(input(
            "local image file must be non-empty and at most 10 MiB",
        ));
    }
    Ok(LocalImage {
        file_name,
        mime,
        bytes,
    })
}

pub(super) struct Http {
    pub client: Client,
    pub origin: Url,
}

impl Http {
    pub fn new(raw: &str, hostname: &str) -> Result<Self, PublishError> {
        let origin = Url::parse(raw).map_err(|_| protocol("invalid publishing endpoint"))?;
        let fixed = origin.scheme() == "https"
            && origin.host_str() == Some(hostname)
            && origin.port().is_none();
        if (!fixed && !is_loopback(&origin))
            || origin.path() != "/"
            || !clean_url(&origin)
            || origin.query().is_some()
        {
            return Err(protocol("unexpected publishing endpoint"));
        }
        let mut builder = Client::builder();
        if is_loopback(&origin) {
            builder = builder.no_proxy();
        }
        let client = builder
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| {
                PublishError::Capability("cannot initialize publishing HTTP client".into())
            })?;
        Ok(Self { client, origin })
    }

    pub fn route(&self, path: &str) -> Url {
        let mut url = self.origin.clone();
        url.set_path(path);
        url
    }

    pub fn binding(&self, account: &str) -> Result<String, PublishError> {
        if !valid_id(account) {
            return Err(PublishError::Input(
                "select an explicit publishing account identity".into(),
            ));
        }
        Ok(format!("{}#{account}", self.origin))
    }

    pub fn storage_url(&self, raw: &str, hosts: &[&str]) -> Result<Url, PublishError> {
        self.storage_url_with_upgrade(raw, hosts, &[])
    }

    pub(super) fn storage_url_with_upgrade(
        &self,
        raw: &str,
        hosts: &[&str],
        http_upgrade_hosts: &[&str],
    ) -> Result<Url, PublishError> {
        let mut url = Url::parse(raw).map_err(|_| protocol("invalid storage endpoint"))?;
        if !clean_url(&url) {
            return Err(protocol(
                "storage endpoint contains forbidden URL components",
            ));
        }
        if is_loopback(&self.origin) {
            if is_loopback(&url) && url.origin() == self.origin.origin() {
                return Ok(url);
            }
            return Err(protocol("unrecognized storage origin"));
        }
        if let Some(host) = url.host_str()
            && url.scheme() == "http"
            && http_upgrade_hosts.contains(&host)
        {
            // URL parsing normalizes away explicit default ports and empty userinfo.
            let authority = raw
                .split_once("://")
                .and_then(|(_, rest)| rest.split(['/', '?', '#']).next());
            if !authority.is_some_and(|value| value.eq_ignore_ascii_case(host)) {
                return Err(protocol("invalid storage upgrade authority"));
            }
            url.set_scheme("https")
                .map_err(|_| protocol("invalid storage scheme"))?;
        }
        if url.scheme() == "https"
            && url.port().is_none()
            && url.host_str().is_some_and(|host| {
                hosts.iter().any(|allowed| {
                    host == *allowed || allowed.starts_with('.') && host.ends_with(allowed)
                })
            })
        {
            return Ok(url);
        }
        Err(protocol("unrecognized storage origin"))
    }
}

pub(super) fn is_loopback(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        }
}

pub(super) fn clean_url(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
}

pub(super) fn secret(credential: &Credential) -> Result<HeaderValue, PublishError> {
    let token = credential()?;
    if token.trim().is_empty() {
        return Err(PublishError::Capability(
            "publishing credential is missing".into(),
        ));
    }
    let mut header = HeaderValue::from_str(&token)
        .map_err(|_| PublishError::Capability("invalid publishing credential".into()))?;
    header.set_sensitive(true);
    Ok(header)
}

/// Scrubbed HTTP interaction captured during an opt-in live E2E run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CassetteEntry {
    pub method: String,
    pub host: String,
    pub path: String,
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_json: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_html: Option<bool>,
}

type CassetteLog = Arc<Mutex<Vec<CassetteEntry>>>;

/// Active cassette recorder guard. Dropping it detaches recording and yields scrubbed entries.
#[derive(Debug, Clone)]
pub struct CassetteRecorder {
    entries: CassetteLog,
}

impl CassetteRecorder {
    #[must_use]
    pub fn snapshot(&self) -> Vec<CassetteEntry> {
        self.entries
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

static ACTIVE_RECORDER: OnceLock<Mutex<Option<CassetteLog>>> = OnceLock::new();

fn recorder_slot() -> &'static Mutex<Option<CassetteLog>> {
    ACTIVE_RECORDER.get_or_init(|| Mutex::new(None))
}

/// Enable or disable process-wide scrubbed HTTP cassette recording for opt-in E2E tests.
pub fn record_cassettes(enabled: bool) -> Option<CassetteRecorder> {
    let mut slot = recorder_slot().lock().ok()?;
    if enabled {
        let entries = Arc::new(Mutex::new(Vec::new()));
        *slot = Some(Arc::clone(&entries));
        Some(CassetteRecorder { entries })
    } else {
        *slot = None;
        None
    }
}

fn current_recorder() -> Option<CassetteLog> {
    recorder_slot().lock().ok()?.clone()
}

pub(crate) fn scrub_json(value: &Value) -> Value {
    fn walk(value: &Value, sensitive: bool) -> Value {
        match value {
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (key, item) in map {
                    let lower = key.to_ascii_lowercase();
                    let is_secret = sensitive
                        || lower.contains("token")
                        || lower.contains("cookie")
                        || lower.contains("secret")
                        || lower.contains("signature")
                        || lower.contains("password")
                        || lower.contains("sess")
                        || lower.contains("pkey")
                        || lower == "ip"
                        || lower.ends_with("_ip")
                        || lower.starts_with("ip_")
                        || lower.contains("phone")
                        || lower.contains("email")
                        || matches!(
                            lower.as_str(),
                            "authorization"
                                | "qr"
                                | "qr_url"
                                | "uuid"
                                | "headers"
                                | "u_url"
                                | "upload_url"
                                | "presigned_url"
                                | "signed_url"
                                | "signedurl"
                                | "user_account"
                        );
                    out.insert(key.clone(), walk(item, is_secret));
                }
                Value::Object(out)
            }
            Value::Array(items) => Value::Array(items.iter().map(|v| walk(v, sensitive)).collect()),
            Value::String(text) if sensitive => Value::String(if text.is_empty() {
                String::new()
            } else {
                "<redacted>".into()
            }),
            Value::String(text)
                if text.contains("X-Amz-Signature=")
                    || text.contains("q-signature")
                    || text.contains("q-sign-algorithm")
                    || text.contains("Signature=") =>
            {
                let base = text.split('?').next().unwrap_or("<redacted-url>");
                Value::String(format!("{base}?<redacted>"))
            }
            Value::Number(_) if sensitive => Value::String("<redacted>".into()),
            other => other.clone(),
        }
    }
    walk(value, false)
}

pub(super) async fn send(request: RequestBuilder) -> Result<Response, PublishError> {
    require_success(response(request).await?)
}

pub(super) async fn response(request: RequestBuilder) -> Result<Response, PublishError> {
    request.send().await.map_err(|error| {
        let message = if error.is_timeout() {
            "platform request timed out"
        } else if error.is_connect() {
            "cannot connect to publishing platform"
        } else if error.is_body() || error.is_decode() {
            "interrupted platform response"
        } else {
            "platform request did not return a complete response"
        };
        PublishError::Pending(message.into())
    })
}

pub(super) fn require_success(reply: Response) -> Result<Response, PublishError> {
    check_status(reply.status().as_u16())?;
    Ok(reply)
}

pub(super) fn check_status(status: u16) -> Result<(), PublishError> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    if matches!(status, 401 | 403) {
        return Err(PublishError::Capability(format!(
            "platform authorization failed (HTTP {status})"
        )));
    }
    if (400..500).contains(&status) && !matches!(status, 408 | 425 | 429 | 499) {
        return Err(PublishError::Rejected(format!(
            "platform returned HTTP {status}"
        )));
    }
    Err(PublishError::Pending(format!(
        "unconfirmed platform HTTP {status}"
    )))
}

/// Status classifier for storage presigned PUTs. Once an op is claimed, a 4xx PUT means
/// no bytes landed and this op_id cannot replay, so settle cleanly as `Rejected` with the HTTP status.
pub(super) fn check_storage_status(status: u16) -> Result<(), PublishError> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    if matches!(status, 401 | 403) {
        return Err(PublishError::Rejected(format!(
            "storage upload authorization failed (HTTP {status})"
        )));
    }
    check_status(status)
}

pub(super) async fn send_storage(request: RequestBuilder) -> Result<Response, PublishError> {
    let reply = response(request).await?;
    check_storage_status(reply.status().as_u16())?;
    Ok(reply)
}

pub(super) async fn bytes(mut reply: Response, maximum: usize) -> Result<Vec<u8>, PublishError> {
    let status = reply.status().as_u16();
    let too_large = || {
        PublishError::Protocol(format!(
            "platform HTTP {status} response exceeds size limit"
        ))
    };
    if reply
        .content_length()
        .is_some_and(|len| len > maximum as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| {
        PublishError::Pending(format!("interrupted platform HTTP {status} response"))
    })? {
        if chunk.len() > maximum - body.len() {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(super) struct RawResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
    pub(super) rotated_cookies: Vec<String>,
    pub(super) set_cookie_headers: Vec<String>,
    pub retry_after: Option<String>,
    pub request_id: Option<String>,
    pub www_authenticate: Option<String>,
}

impl RawResponse {
    async fn read(reply: Response) -> Result<Self, PublishError> {
        let status = reply.status().as_u16();
        let rotated_cookies = set_cookie_values(&reply);
        let set_cookie_headers = reply
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|header| header.to_str().ok().map(str::to_owned))
            .collect();
        let content_type = reply
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|header| header.to_str().ok())
            .map(str::to_owned);
        let retry_after = reply
            .headers()
            .get(RETRY_AFTER)
            .and_then(|header| header.to_str().ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value.len() <= 64);
        let request_id = ["x-request-id", "cf-ray", "x-trace-id", "x-amzn-requestid"]
            .into_iter()
            .find_map(|name| {
                reply
                    .headers()
                    .get(name)
                    .and_then(|header| header.to_str().ok())
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty() && value.len() <= 128)
            });
        let www_authenticate = reply
            .headers()
            .get(WWW_AUTHENTICATE)
            .and_then(|header| header.to_str().ok())
            .and_then(|value| value.split_whitespace().next())
            .map(str::to_owned);
        let body = bytes(reply, MAX_RESPONSE_BYTES).await.map_err(|error| {
            // A broken error body must preserve a definitive platform rejection.
            check_status(status).err().unwrap_or(error)
        })?;
        Ok(Self {
            status,
            content_type,
            body,
            rotated_cookies,
            set_cookie_headers,
            retry_after,
            request_id,
            www_authenticate,
        })
    }

    pub(super) fn is_html(&self) -> bool {
        let media_html = self
            .content_type
            .as_deref()
            .and_then(|value| value.split(';').next())
            .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/html"));
        if media_html {
            return true;
        }
        let prefix = self.body.iter().take(64).copied().collect::<Vec<_>>();
        let text = String::from_utf8_lossy(&prefix);
        let trimmed = text.trim_start().to_ascii_lowercase();
        trimmed.starts_with("<!doctype html") || trimmed.starts_with("<html")
    }

    pub(super) fn json(&self) -> Result<Value, PublishError> {
        serde_json::from_slice(&self.body).map_err(|_| {
            let detail = if self.is_html() {
                "returned HTML instead of JSON"
            } else {
                "returned invalid JSON"
            };
            PublishError::Protocol(format!("platform HTTP {} {detail}", self.status))
        })
    }

    pub(super) fn success_json(&self) -> Result<Value, PublishError> {
        check_status(self.status)?;
        self.json()
    }
}

pub(super) async fn raw(request: RequestBuilder) -> Result<RawResponse, PublishError> {
    let meta = current_recorder().and_then(|recorder| {
        let cloned = request.try_clone()?;
        let built = cloned.build().ok()?;
        let method = built.method().as_str().to_owned();
        let host = built.url().host_str().unwrap_or_default().to_owned();
        let path = built.url().path().to_owned();
        Some((recorder, method, host, path))
    });
    let reply = RawResponse::read(response(request).await?).await?;
    if let Some((recorder, method, host, path)) = meta {
        let response_json = serde_json::from_slice::<Value>(&reply.body)
            .ok()
            .map(|value| scrub_json(&value));
        let response_html = if response_json.is_none() && reply.is_html() {
            Some(true)
        } else {
            None
        };
        if let Ok(mut entries) = recorder.lock() {
            entries.push(CassetteEntry {
                method,
                host,
                path,
                status: reply.status,
                content_type: reply.content_type.clone(),
                response_json,
                response_html,
            });
        }
    }
    Ok(reply)
}

pub(super) fn positive(s: &str) -> bool {
    s.parse::<u64>()
        .is_ok_and(|number| number > 0 && number.to_string() == s)
}

pub(super) fn id_field(value: &Value, aliases: &[&str]) -> Option<String> {
    aliases.iter().find_map(|key| identifier(&value[*key]))
}

pub(super) fn list_or_field<'a>(value: &'a Value, aliases: &[&str]) -> Option<&'a Vec<Value>> {
    value
        .as_array()
        .or_else(|| aliases.iter().find_map(|key| value[*key].as_array()))
}

pub(super) fn identifier(value: &Value) -> Option<String> {
    let id = match value {
        Value::String(id) => id.clone(),
        Value::Number(number) => number.as_u64()?.to_string(),
        _ => return None,
    };
    valid_id(&id).then_some(id)
}

pub(super) fn required_id(value: &Value) -> Result<String, PublishError> {
    identifier(value).ok_or_else(|| protocol("platform response omitted the resource identity"))
}

pub(super) fn number(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn protocol(message: &str) -> PublishError {
    PublishError::Protocol(message.into())
}

pub(super) fn input(message: &str) -> PublishError {
    PublishError::Input(message.into())
}

pub(super) fn set_cookie_values(reply: &Response) -> Vec<String> {
    reply
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|h| {
            let (_, value) = h.to_str().ok()?.split(';').next()?.split_once('=')?;
            (!value.is_empty()).then(|| value.to_owned())
        })
        .collect()
}

pub(super) fn cookie_echo(cookie: &str, message: &str) -> bool {
    cookie
        .split(';')
        .filter_map(|pair| pair.split_once('='))
        .any(|(_, value)| !value.is_empty() && message.contains(value))
}

pub(super) fn echoes_credential(payload: &Value, message: &str) -> bool {
    fn contains(value: &Value, message: &str, private: bool) -> bool {
        match value {
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                let key = key.to_ascii_lowercase();
                let sensitive = key.contains("token")
                    || key.contains("cookie")
                    || key.contains("secret")
                    || matches!(
                        key.as_str(),
                        "authorization"
                            | "qr"
                            | "qr_url"
                            | "uuid"
                            | "headers"
                            | "password"
                            | "pkey"
                            | "user_pkey"
                            | "user_ip"
                            | "user_account"
                            | "ntes_yd_sess"
                            | "ntes_sess"
                    );
                contains(value, message, private || sensitive)
            }),
            Value::Array(rows) => rows.iter().any(|v| contains(v, message, private)),
            Value::String(text) => {
                private
                    && !text.is_empty()
                    && (message.contains(text)
                        || cookie_echo(text, message)
                        || text
                            .strip_prefix("Bearer ")
                            .is_some_and(|secret| !secret.is_empty() && message.contains(secret)))
            }
            Value::Number(n) => private && message.contains(&n.to_string()),
            _ => false,
        }
    }
    contains(payload, message, false)
}

pub(super) fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

pub(super) fn matches_text(text: &str, digest: &crate::ArtifactDigest) -> bool {
    let matches = |bytes| blake3::hash(bytes).to_hex().as_str() == digest.blake3;
    matches(text.as_bytes()) || matches(normalize_newlines(text).as_bytes())
}

pub(super) fn fingerprint(value: &Value) -> String {
    blake3::hash(value.to_string().as_bytes())
        .to_hex()
        .to_string()
}

pub(super) async fn matches_bytes(
    request: RequestBuilder,
    digest: &crate::ArtifactDigest,
) -> Result<bool, PublishError> {
    let mut reply = send(request).await?;
    if reply
        .content_length()
        .is_some_and(|len| len != digest.bytes)
    {
        return Ok(false);
    }
    let mut hasher = blake3::Hasher::new();
    let mut remaining = digest.bytes;
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(|_| PublishError::Pending("interrupted published artifact readback".into()))?
    {
        let Some(left) = remaining.checked_sub(chunk.len() as u64) else {
            return Ok(false);
        };
        remaining = left;
        hasher.update(&chunk);
    }
    Ok(remaining == 0 && hasher.finalize().to_hex().as_str() == digest.blake3)
}

#[derive(Default)]
pub(super) struct PageTotal(Option<u64>);

impl PageTotal {
    pub fn observe(
        &mut self,
        next: Option<u64>,
        error: impl FnOnce() -> PublishError,
    ) -> Result<(), PublishError> {
        if let Some(next) = next {
            if self.0.is_some_and(|previous| previous != next) {
                return Err(error());
            }
            self.0 = Some(next);
        }
        Ok(())
    }

    pub fn complete(
        &self,
        seen: usize,
        rows: usize,
        end_without_total: bool,
        error: impl FnOnce() -> PublishError,
    ) -> Result<bool, PublishError> {
        let Some(total) = self.0 else {
            return Ok(end_without_total);
        };
        match (seen as u64).cmp(&total) {
            std::cmp::Ordering::Equal => Ok(true),
            std::cmp::Ordering::Less if rows != 0 => Ok(false),
            _ => Err(error()),
        }
    }
}

#[derive(Default)]
pub(super) struct PageCoverage {
    total: PageTotal,
    ids: std::collections::HashSet<String>,
}

impl PageCoverage {
    pub fn include(
        &mut self,
        total: &Value,
        rows: usize,
        limit: usize,
        ids: impl Iterator<Item = Result<String, PublishError>>,
    ) -> Result<bool, PublishError> {
        let invalid = || protocol("platform pagination is incomplete or inconsistent");
        let total = number(total).ok_or_else(invalid)?;
        self.total.observe(Some(total), invalid)?;
        if rows > limit {
            return Err(invalid());
        }
        for id in ids {
            if !self.ids.insert(id?) {
                return Err(invalid());
            }
        }
        self.total.complete(self.ids.len(), rows, false, invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_only_exact_clean_allowlisted_storage_hosts() {
        let http = Http::new("https://api.test", "api.test").unwrap();
        let hosts = [".cdn.test", "files.test"];
        let upgrade = ["images.cdn.test"];
        let valid = "http://images.cdn.test/a%20b?signature=fixture";
        assert_eq!(
            http.storage_url_with_upgrade(valid, &hosts, &upgrade)
                .unwrap()
                .as_str(),
            "https://images.cdn.test/a%20b?signature=fixture"
        );
        assert!(http.storage_url(valid, &hosts).is_err());
        for raw in [
            "http://other.cdn.test/a",
            "http://sub.images.cdn.test/a",
            "http://images.cdn.test.evil/a",
            "http://images.cdn.test:80/a",
            "http://images.cdn.test:443/a",
            "http://user@images.cdn.test/a",
            "http://@images.cdn.test/a",
            "http://images.cdn.test/a#fragment",
        ] {
            assert!(
                http.storage_url_with_upgrade(raw, &hosts, &upgrade)
                    .is_err(),
                "{raw}"
            );
        }
        assert!(
            http.storage_url_with_upgrade(valid, &["files.test"], &upgrade)
                .is_err()
        );
        let local = Http::new("http://127.0.0.1:8123", "api.test").unwrap();
        assert!(
            local
                .storage_url_with_upgrade(valid, &hosts, &upgrade)
                .is_err()
        );
        assert!(local.storage_url("http://127.0.0.1:8123/a", &hosts).is_ok());
        assert!(
            local
                .storage_url("http://127.0.0.1:8124/a", &hosts)
                .is_err()
        );
    }

    async fn fixture(response: &[u8]) -> Result<RawResponse, PublishError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let http = Http::new(&url, "api.test").unwrap();
        let serve = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            socket.write_all(response).await.unwrap();
        };
        let (_, result) = tokio::join!(serve, raw(http.client.get(url)));
        result
    }

    #[tokio::test]
    async fn raw_preserves_status_media_type_and_bytes_including_errors() {
        let reply = fixture(b"HTTP/1.1 401 Unauthorized\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: 7\r\n\r\nprivate").await.unwrap();
        assert_eq!(reply.status, 401);
        assert_eq!(
            reply.content_type.as_deref(),
            Some("text/html; charset=UTF-8")
        );
        assert_eq!(reply.body, b"private");
        let diagnostic = reply.json().unwrap_err().to_string();
        assert!(diagnostic.contains("401") && !diagnostic.contains("private"));
        let err = fixture(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                MAX_RESPONSE_BYTES + 1
            )
            .as_bytes(),
        )
        .await
        .err()
        .unwrap();
        assert!(matches!(err, PublishError::Protocol(_)));
    }
}
