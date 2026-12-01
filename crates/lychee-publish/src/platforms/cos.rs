//! Tencent COS v5 canonical signing and strict object addressing.

use std::collections::BTreeMap;
use std::fmt::{self, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, HeaderValue};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use url::Url;

use super::http::{Http, input, protocol, send};
use crate::{Artifact, ArtifactDigest, PublishError};

/// A validated, credential-free COS object address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CosObject {
    pub origin: String,
    pub key: String,
}

impl CosObject {
    /// Validate the exact HTTPS origin and decoded object key.
    ///
    /// # Errors
    ///
    /// Returns an input error for a non-COS origin or ambiguous key.
    pub fn new(origin: &str, key: &str) -> Result<Self, PublishError> {
        let host = origin
            .strip_prefix("https://")
            .map(|value| value.strip_suffix('/').unwrap_or(value))
            .ok_or_else(|| input("invalid COS origin"))?;
        host.strip_suffix(".cos.ap-shanghai.myqcloud.com")
            .or_else(|| host.strip_suffix(".cos.ap-beijing.myqcloud.com"))
            .filter(|bucket| {
                !bucket.is_empty()
                    && bucket.len() <= 63
                    && !bucket.starts_with('-')
                    && !bucket.ends_with('-')
                    && bucket.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })
            .ok_or_else(|| input("invalid COS origin"))?;
        if key.len() > 1024
            || key.contains(['\\', '?', '#', '%'])
            || key.chars().any(char::is_control)
            || key.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(input("invalid COS object key"));
        }
        Ok(Self {
            origin: format!("https://{host}"),
            key: key.into(),
        })
    }

    /// Construct the encoded URL from the original object components.
    ///
    /// # Errors
    ///
    /// Returns an error if deserialized input fails the address constraints.
    pub fn url(&self) -> Result<Url, PublishError> {
        let valid = Self::new(&self.origin, &self.key)?;
        let mut url = Url::parse(&valid.origin).map_err(|_| input("invalid COS origin"))?;
        url.path_segments_mut()
            .map_err(|_| input("invalid COS origin"))?
            .clear()
            .extend(valid.key.split('/'));
        Ok(url)
    }
}

/// Explicit canonical inputs to a COS v5 signature.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CosSigningInput {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub query: Vec<(String, String)>,
    pub secret_id: String,
    pub secret_key: String,
    pub start: u64,
    pub end: u64,
}

impl fmt::Debug for CosSigningInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CosSigningInput")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// Compute a COS v5 authorization value using the decoded HTTP path.
///
/// # Errors
///
/// Returns an input error for malformed signing fields.
pub fn sign_v5(input_data: &CosSigningInput) -> Result<String, PublishError> {
    let CosSigningInput {
        method,
        path,
        headers,
        query,
        secret_id,
        secret_key,
        start,
        end,
    } = input_data;
    if method.is_empty()
        || !method.bytes().all(|byte| byte.is_ascii_alphabetic())
        || !path.starts_with('/')
        || path.chars().any(char::is_control)
        || secret_id.is_empty()
        || !secret_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
        || secret_key.is_empty()
        || start >= end
        || headers.iter().any(|(name, value)| {
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_err()
                || HeaderValue::from_str(value).is_err()
        })
        || query.iter().any(|(name, _)| name.is_empty())
    {
        return Err(input("invalid COS signature input"));
    }
    let (header_list, canonical_headers) = canonical(headers);
    let (query_list, canonical_query) = canonical(query);
    let lifetime = format!("{start};{end}");
    let canonical_request = format!(
        "{}\n{path}\n{canonical_query}\n{canonical_headers}\n",
        method.to_ascii_lowercase(),
    );
    let hashed = hex::encode(Sha1::digest(canonical_request.as_bytes()));
    let sign_key = mac(secret_key, &lifetime)?;
    let signature = mac(&sign_key, &format!("sha1\n{lifetime}\n{hashed}\n"))?;
    Ok(format!(
        "q-sign-algorithm=sha1&q-ak={secret_id}&q-sign-time={lifetime}&q-key-time={lifetime}&q-header-list={header_list}&q-url-param-list={query_list}&q-signature={signature}"
    ))
}

fn mac(key: &str, message: &str) -> Result<String, PublishError> {
    let mut mac = Hmac::<Sha1>::new_from_slice(key.as_bytes())
        .map_err(|_| input("invalid COS signing key"))?;
    mac.update(message.as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

fn canonical(values: &[(String, String)]) -> (String, String) {
    let mut sorted = BTreeMap::<_, Vec<_>>::new();
    for (key, value) in values {
        sorted
            .entry(encode(key).to_ascii_lowercase())
            .or_default()
            .push(value);
    }
    let mut names = Vec::new();
    let mut pairs = Vec::new();
    for (name, mut values) in sorted {
        values.sort_unstable();
        for value in values {
            names.push(name.clone());
            pairs.push(format!("{name}={}", encode(value)));
        }
    }
    (names.join(";"), pairs.join("&"))
}

fn encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[derive(Deserialize)]
pub(super) struct TemporaryCredential {
    #[serde(rename = "TmpSecretID")]
    secret_id: String,
    #[serde(rename = "TmpSecretKey")]
    secret_key: String,
    #[serde(rename = "Token")]
    token: String,
}

pub(super) async fn put(
    http: &Http,
    object: &CosObject,
    credentials: TemporaryCredential,
    artifact: &Artifact,
    digest: &ArtifactDigest,
) -> Result<(), PublishError> {
    let url = object.url()?;
    let host = url
        .host_str()
        .ok_or_else(|| protocol("invalid COS origin"))?
        .to_owned();
    let md5 = hex::decode(&digest.md5).map_err(|_| protocol("invalid COS checksum"))?;
    let md5 = STANDARD.encode(md5);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| protocol("invalid signing clock"))?
        .as_secs();
    let token = credentials.token;
    if token.is_empty() {
        return Err(protocol("missing COS security token"));
    }
    let authorization = sign_v5(&CosSigningInput {
        method: "PUT".into(),
        path: format!("/{}", object.key),
        headers: vec![
            ("host".into(), host.clone()),
            ("content-md5".into(), md5.clone()),
            ("content-length".into(), digest.bytes.to_string()),
            ("x-cos-storage-class".into(), "STANDARD".into()),
            ("x-cos-security-token".into(), token.clone()),
        ],
        query: vec![],
        secret_id: credentials.secret_id,
        secret_key: credentials.secret_key,
        start: now.saturating_sub(30),
        end: now.saturating_add(300),
    })?;
    let mut token =
        HeaderValue::from_str(&token).map_err(|_| protocol("invalid COS security token"))?;
    token.set_sensitive(true);
    let mut authorization =
        HeaderValue::from_str(&authorization).map_err(|_| protocol("invalid COS authorization"))?;
    authorization.set_sensitive(true);
    let endpoint = if super::http::is_loopback(&http.origin) {
        http.route(url.path())
    } else {
        url
    };
    let reply = send(
        http.client
            .put(endpoint)
            .header("Host", host)
            .header(AUTHORIZATION, authorization)
            .header(CONTENT_LENGTH, digest.bytes)
            .header("Content-MD5", md5)
            .header("x-cos-storage-class", "STANDARD")
            .header("x-cos-security-token", token)
            .body(artifact.bytes().to_vec()),
    )
    .await?;
    let matches = reply
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim_matches('"').eq_ignore_ascii_case(&digest.md5));
    if !matches {
        return Err(PublishError::Pending(
            "COS upload checksum awaits verification".into(),
        ));
    }
    Ok(())
}
