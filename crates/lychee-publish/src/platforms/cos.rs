//! Tencent COS v5 canonical signing and strict object addressing.

use std::collections::BTreeMap;
use std::fmt::{self, Write};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use url::Url;

use super::http::{Http, input, protocol};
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
        host.strip_suffix(".myqcloud.com")
            .and_then(|value| value.split_once(".cos."))
            .filter(|(_, region)| {
                matches!(
                    *region,
                    "ap-shanghai"
                        | "ap-beijing"
                        | "ap-chengdu"
                        | "ap-guangzhou"
                        | "ap-nanjing"
                        | "ap-chongqing"
                        | "ap-hongkong"
                )
            })
            .map(|(bucket, _)| bucket)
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
    #[serde(rename = "TmpSecretID", alias = "tmpSecretId")]
    secret_id: String,
    #[serde(rename = "TmpSecretKey", alias = "tmpSecretKey")]
    secret_key: String,
    #[serde(rename = "Token", alias = "sessionToken")]
    token: String,
    #[serde(rename = "StartTime", alias = "startTime", default)]
    pub start_time: Option<u64>,
    #[serde(rename = "ExpiredTime", alias = "expiredTime", default)]
    pub expired_time: Option<u64>,
}

impl TemporaryCredential {
    /// Unwrap one or two `Credentials` envelopes while preserving the tightest outer lifetime.
    pub(super) fn from_grant(grant: &serde_json::Value) -> Result<Self, PublishError> {
        #[derive(Deserialize)]
        struct Lifetime {
            #[serde(rename = "StartTime", alias = "startTime")]
            start: Option<u64>,
            #[serde(rename = "ExpiredTime", alias = "expiredTime")]
            end: Option<u64>,
        }
        let invalid = || protocol("invalid COS temporary credentials");
        let mut cursor = grant;
        let mut start = None;
        let mut end = None;
        for _ in 0..2 {
            let Some(inner) = cursor
                .get("Credentials")
                .or_else(|| cursor.get("credentials"))
            else {
                break;
            };
            let outer = Lifetime::deserialize(cursor).map_err(|_| invalid())?;
            start = start.max(outer.start);
            end = end.into_iter().chain(outer.end).min();
            cursor = inner;
        }
        let mut credentials = Self::deserialize(cursor).map_err(|_| invalid())?;
        credentials.start_time = credentials.start_time.max(start);
        credentials.expired_time = credentials.expired_time.into_iter().chain(end).min();
        Ok(credentials)
    }

    fn signing_window(&self, now: u64) -> Result<(u64, u64), PublishError> {
        if self
            .start_time
            .zip(self.expired_time)
            .is_some_and(|(start, end)| start >= end)
        {
            return Err(protocol("invalid COS credential lifetime"));
        }
        if self.expired_time.is_some_and(|end| end <= now) {
            return Err(PublishError::Pending(
                "COS temporary credentials expired".into(),
            ));
        }
        if self.start_time.is_some_and(|start| start > now) {
            return Err(PublishError::Pending(
                "COS temporary credentials are not valid yet".into(),
            ));
        }
        let start = now.saturating_sub(30).max(self.start_time.unwrap_or(0));
        let end = now
            .saturating_add(300)
            .min(self.expired_time.unwrap_or(u64::MAX));
        Ok((start, end))
    }
}

pub(super) async fn put(
    http: &Http,
    object: &CosObject,
    credentials: TemporaryCredential,
    artifact: &Artifact,
    digest: &ArtifactDigest,
) -> Result<(), PublishError> {
    put_bytes(
        http,
        object,
        credentials,
        artifact.bytes(),
        &digest.md5,
        None,
    )
    .await
}

pub(super) async fn put_bytes(
    http: &Http,
    object: &CosObject,
    credentials: TemporaryCredential,
    bytes: &[u8],
    md5_hex: &str,
    content_type: Option<&str>,
) -> Result<(), PublishError> {
    let url = object.url()?;
    let host = url
        .host_str()
        .ok_or_else(|| protocol("invalid COS origin"))?
        .to_owned();
    let mut md5 = [0; 16];
    hex::decode_to_slice(md5_hex, &mut md5).map_err(|_| protocol("invalid COS checksum"))?;
    let md5 = STANDARD.encode(md5);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| protocol("invalid signing clock"))?
        .as_secs();
    let (start, end) = credentials.signing_window(now)?;
    let token = credentials.token;
    if token.is_empty() {
        return Err(protocol("missing COS security token"));
    }
    let mut headers = vec![
        ("host".into(), host.clone()),
        ("content-md5".into(), md5.clone()),
        ("content-length".into(), bytes.len().to_string()),
        ("x-cos-storage-class".into(), "STANDARD".into()),
        ("x-cos-security-token".into(), token.clone()),
    ];
    if let Some(media) = content_type {
        headers.push(("content-type".into(), media.into()));
    }
    let authorization = sign_v5(&CosSigningInput {
        method: "PUT".into(),
        path: format!("/{}", object.key),
        headers,
        query: vec![],
        secret_id: credentials.secret_id,
        secret_key: credentials.secret_key,
        start,
        end,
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
    let mut request = http
        .client
        .put(endpoint)
        .header("Host", host)
        .header(AUTHORIZATION, authorization)
        .header(CONTENT_LENGTH, bytes.len())
        .header("Content-MD5", md5)
        .header("x-cos-storage-class", "STANDARD")
        .header("x-cos-security-token", token);
    if let Some(media) = content_type {
        request = request.header(CONTENT_TYPE, media);
    }
    let reply = super::http::send_storage(request.body(bytes.to_vec())).await?;
    let matches = reply
        .headers()
        .get("etag")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim_matches('"').eq_ignore_ascii_case(md5_hex));
    if !matches {
        return Err(PublishError::Pending(
            "COS upload checksum awaits verification".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn object_accepts_only_supported_regions_and_single_bucket_labels() {
        for region in [
            "ap-shanghai",
            "ap-beijing",
            "ap-chengdu",
            "ap-guangzhou",
            "ap-nanjing",
            "ap-chongqing",
            "ap-hongkong",
        ] {
            let host = format!("https://bucket-123.cos.{region}.myqcloud.com");
            assert!(CosObject::new(&host, "images/logo.png").is_ok());
        }
        for host in [
            "a.b.cos.ap-shanghai.myqcloud.com",
            "-a.cos.ap-beijing.myqcloud.com",
            "a.cos.ap-singapore.myqcloud.com",
            "a.cos.ap-hongkong.myqcloud.com.example",
        ] {
            assert!(CosObject::new(&format!("https://{host}"), "images/logo.png").is_err());
        }
    }

    #[test]
    fn signing_window_respects_flat_and_wrapped_sts_grants() {
        let keys = json!({"TmpSecretID":"id","TmpSecretKey":"key","Token":"token"});
        let flat = TemporaryCredential::from_grant(&keys).unwrap();
        assert_eq!(flat.signing_window(100).unwrap(), (70, 400));
        let nested = TemporaryCredential::from_grant(&json!({
            "startTime": 95, "expiredTime": 120, "Credentials": keys
        }))
        .unwrap();
        assert_eq!(nested.signing_window(100).unwrap(), (95, 120));
        let mut keys = keys;
        keys["StartTime"] = json!(90);
        keys["ExpiredTime"] = json!(110);
        let flat = TemporaryCredential::from_grant(&keys).unwrap();
        assert_eq!(flat.signing_window(100).unwrap(), (90, 110));
        assert!(matches!(
            flat.signing_window(89),
            Err(PublishError::Pending(_))
        ));
        assert!(matches!(
            flat.signing_window(110),
            Err(PublishError::Pending(_))
        ));
        let nested = TemporaryCredential::from_grant(&json!({
            "StartTime": 95, "ExpiredTime": 120, "Credentials": keys,
        }))
        .unwrap();
        assert_eq!(nested.signing_window(100).unwrap(), (95, 110));
        let double_nested = TemporaryCredential::from_grant(&json!({
            "Credentials": {
                "StartTime": 98,
                "ExpiredTime": 115,
                "Credentials": {
                    "tmpSecretId": "id",
                    "tmpSecretKey": "key",
                    "sessionToken": "token"
                }
            }
        }))
        .unwrap();
        assert_eq!(double_nested.signing_window(100).unwrap(), (98, 115));
        keys["StartTime"] = json!(111);
        assert!(matches!(
            TemporaryCredential::from_grant(&keys)
                .unwrap()
                .signing_window(100),
            Err(PublishError::Protocol(_))
        ));
    }

    #[tokio::test]
    async fn component_upload_signs_and_sends_content_type_and_bytes() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

        let payload = b"component bytes";
        let md5 = hex::encode(md5::Md5::digest(payload));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = Http::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            "api.test",
        )
        .unwrap();
        let object =
            CosObject::new("https://a.cos.ap-chengdu.myqcloud.com", "images/blob").unwrap();
        let grant = TemporaryCredential::from_grant(
            &json!({"TmpSecretID":"id","TmpSecretKey":"key","Token":"token"}),
        )
        .unwrap();
        let serve = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut headers = String::new();
            loop {
                let start = headers.len();
                assert!(reader.read_line(&mut headers).await.unwrap() > 0);
                if &headers[start..] == "\r\n" {
                    break;
                }
            }
            assert!(headers.starts_with("PUT /images/blob "));
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("\r\ncontent-type: image/png\r\n")
            );
            assert!(headers.contains("q-header-list=content-length;content-md5;content-type;host;x-cos-security-token;x-cos-storage-class"));
            let mut received = [0; 15];
            reader.read_exact(&mut received).await.unwrap();
            assert_eq!(&received, payload);
            socket
                .write_all(
                    format!("HTTP/1.1 200 OK\r\nETag: \"{md5}\"\r\nContent-Length: 0\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
        };
        let (_, result) = tokio::join!(
            serve,
            put_bytes(&http, &object, grant, payload, &md5, Some("image/png"))
        );
        result.unwrap();
    }
}
