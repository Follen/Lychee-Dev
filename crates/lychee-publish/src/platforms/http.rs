use std::time::Duration;

use reqwest::header::HeaderValue;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::Value;
use url::{Host, Url};

use crate::PublishError;
use crate::platform::valid_id;

pub(super) const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub(super) type Credential = Box<dyn Fn() -> Result<String, PublishError> + Send + Sync>;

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
        let client = Client::builder()
            .no_proxy()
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
        let url = Url::parse(raw).map_err(|_| protocol("invalid storage endpoint"))?;
        if !clean_url(&url) {
            return Err(protocol(
                "storage endpoint contains forbidden URL components",
            ));
        }
        if is_loopback(&self.origin) {
            if is_loopback(&url) && url.origin() == self.origin.origin() {
                return Ok(url);
            }
        } else if url.scheme() == "https"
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

pub(super) async fn send(request: RequestBuilder) -> Result<Response, PublishError> {
    require_success(response(request).await?)
}

pub(super) async fn response(request: RequestBuilder) -> Result<Response, PublishError> {
    request.send().await.map_err(|_| {
        PublishError::Pending("platform request did not return a complete response".into())
    })
}

pub(super) fn require_success(reply: Response) -> Result<Response, PublishError> {
    let status = reply.status();
    if status.is_success() {
        return Ok(reply);
    }
    if status.is_client_error() && !matches!(status.as_u16(), 408 | 409 | 425 | 429 | 499) {
        return Err(PublishError::Rejected(format!(
            "platform returned HTTP {}",
            status.as_u16()
        )));
    }
    Err(PublishError::Pending(format!(
        "unconfirmed platform HTTP {}",
        status.as_u16()
    )))
}

pub(super) async fn bytes(mut reply: Response, maximum: usize) -> Result<Vec<u8>, PublishError> {
    if reply
        .content_length()
        .is_some_and(|len| len > maximum as u64)
    {
        return Err(protocol("platform response exceeds size limit"));
    }
    let mut body = Vec::new();
    while let Some(chunk) = reply
        .chunk()
        .await
        .map_err(|_| PublishError::Pending("interrupted platform response".into()))?
    {
        if chunk.len() > maximum - body.len() {
            return Err(protocol("platform response exceeds size limit"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

pub(super) async fn json(request: RequestBuilder) -> Result<Value, PublishError> {
    json_body(send(request).await?).await
}

pub(super) async fn json_body(reply: Response) -> Result<Value, PublishError> {
    let bytes = bytes(reply, MAX_RESPONSE_BYTES).await?;
    serde_json::from_slice(&bytes).map_err(|_| protocol("invalid platform response JSON"))
}

pub(super) fn positive(s: &str) -> bool {
    s.parse::<u64>()
        .is_ok_and(|number| number > 0 && number.to_string() == s)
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
pub(super) struct PageCoverage {
    total: Option<u64>,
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
        if self.total.is_some_and(|previous| previous != total) || rows > limit {
            return Err(invalid());
        }
        self.total = Some(total);
        for id in ids {
            if !self.ids.insert(id?) {
                return Err(invalid());
            }
        }
        let count = self.ids.len() as u64;
        if count > total || (rows == 0 && count < total) {
            return Err(invalid());
        }
        Ok(count == total)
    }
}
