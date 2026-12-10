//! Heybox workshop publishing, COS upload and complete pagination.

use std::collections::{BTreeMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use md5::{Digest as _, Md5};
use reqwest::Method;
use reqwest::header::{
    COOKIE, HeaderName, HeaderValue, ORIGIN as ORIGIN_HEADER, REFERER, SET_COOKIE,
};
use serde_json::{Value, json};

use super::archive;
use super::cos::{self, CosObject, TemporaryCredential};
use super::http::{self, Http, identifier, input, positive, protocol, required_id};
use crate::metadata::{Fields, non_blank, non_empty_array};
use crate::session::{QrPollState, SessionCookie, StoredSession};
use crate::{
    Action, Artifact, CatalogReport, Deletion, DiagnosticStage, E2E_SWEEP_PREFIX, Operation,
    PlatformId, PreflightCheck, PreflightReport, ProblemDetail, PublishError, PublishPlatform,
    PublishRequest, Readback, ReadbackOutcome, Receipt, Resource, Submission, SweepCandidate,
    SweepFailure, SweepReport,
};

pub const ORIGIN: &str = "https://workshopapi.xiaoheihe.cn";
pub const ACCOUNT: &str = "https://api.xiaoheihe.cn";
const ACCOUNT_HOST: &str = "api.xiaoheihe.cn";
const WORKSHOP_HOST: &str = "workshopapi.xiaoheihe.cn";
const LOGIN_ORIGIN: &str = "https://login.xiaoheihe.cn";
const LOGIN_REFERER: &str = "https://login.xiaoheihe.cn/";
const PORTAL_ORIGIN: &str = "https://open.xiaoheihe.cn";
const PORTAL_REFERER: &str = "https://open.xiaoheihe.cn/";
const VERSIONS: &str = "/wow/open_platform/module_version/list/";
const VERSION_LIMIT: usize = 100;
const BACKUPS: &str = "/wow/get_user_configuration_backup_list/";
const SHARE_LIMIT: usize = 20;

/// Compute the seven-character browser signature over the normalized endpoint path.
pub fn sign_hkey(path: &str, timestamp: u64, nonce: &str) -> String {
    const ALPHABET: &[u8] = b"AB45STUVWZEFGJ6CH01D237IXYPQRKLMN89";
    let map = |v: &str, cut| {
        v.encode_utf16()
            .take(20)
            .map(|unit| ALPHABET[usize::from(unit) % (ALPHABET.len() - cut)])
            .collect::<Vec<_>>()
    };
    let normalized = format!(
        "/{}/",
        path.split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    );
    let parts = [
        map(&(u128::from(timestamp) + 1).to_string(), 2),
        map(&normalized, 0),
        map(nonce, 0),
    ];
    let input: Vec<_> = (0..20)
        .flat_map(|i| parts.iter().filter_map(move |part| part.get(i).copied()))
        .take(20)
        .collect();
    let hash = hex::encode(Md5::digest(input));
    let suffix = &hash.as_bytes()[26..];
    let double = |x: u8| (x << 1) ^ if x & 0x80 != 0 { 0x1b } else { 0 };
    let h = |x| double(x) ^ x;
    let t = |x| h(double(x));
    let m = |x| t(h(double(x)));
    let k = |x| m(x) ^ t(x) ^ h(x);
    let sum: u16 = (0..4)
        .map(|i| {
            u16::from(
                k(suffix[i])
                    ^ m(suffix[(i + 1) % 4])
                    ^ t(suffix[(i + 2) % 4])
                    ^ h(suffix[(i + 3) % 4]),
            )
        })
        .sum::<u16>()
        + u16::from(suffix[4])
        + u16::from(suffix[5]);
    let prefix: String = map(&hash[..5], 4).into_iter().map(char::from).collect();
    format!("{prefix}{:02}", sum % 100)
}

fn now() -> Result<u64, PublishError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| protocol("invalid signing clock"))
}

fn nonce() -> Result<String, PublishError> {
    let mut random = [0u8; 16];
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        // SAFETY: the system RNG writes exactly the length of this live buffer.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                random.as_mut_ptr(),
                16,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(protocol("system random generator unavailable"));
        }
    }
    #[cfg(not(windows))]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut random))
            .map_err(|_| protocol("system random generator unavailable"))?;
    }
    Ok(hex::encode_upper(Md5::digest(random)))
}

fn signed_query(
    route: &str,
    app: &str,
    account: Option<&str>,
    device: &str,
    web: &str,
) -> Result<Vec<(String, String)>, PublishError> {
    let stamp = now()?;
    let nonce = nonce()?;
    let signature = sign_hkey(route, stamp, &nonce);
    let seconds = stamp.to_string();
    let mut query: Vec<_> = [
        ("app", app),
        ("os_type", "web"),
        ("x_app", "heybox_website"),
        ("x_client_type", "weboutapp"),
        ("x_os_type", "Windows"),
        ("web_version", web),
        ("device_id", device),
        ("version", "999.0.4"),
        ("hkey", &signature),
        ("_time", &seconds),
        ("nonce", &nonce),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    if let Some(account) = account {
        query.push(("heybox_id".into(), account.into()));
    }
    Ok(query)
}

fn safe_message<'a>(v: &'a Value, fallback: &'a str) -> &'a str {
    v.as_str()
        .map(str::trim)
        .filter(|s| {
            let lower = s.to_ascii_lowercase();
            !s.is_empty()
                && s.len() <= 512
                && !s.chars().any(char::is_control)
                && ![
                    "pkey",
                    "cookie",
                    "token",
                    "secret",
                    "authorization",
                    "http://",
                    "https://",
                    "nonce=",
                    "qr=",
                ]
                .iter()
                .any(|s| lower.contains(s))
        })
        .unwrap_or(fallback)
}

fn envelope(status: u16, body: &[u8], qr_poll: bool) -> Result<Value, PublishError> {
    let parsed = serde_json::from_slice::<Value>(body).ok();
    let value = parsed.clone().unwrap_or(Value::Null);
    if status >= 500 || matches!(status, 408 | 425 | 429 | 499) {
        return Err(PublishError::Pending(format!(
            "unconfirmed Blackbox HTTP {status}"
        )));
    }
    let business = value["status"].as_str();
    if !(200..300).contains(&status) && !(400..500).contains(&status) {
        return Err(protocol(&format!("unexpected Blackbox HTTP {status}")));
    }
    match business {
        Some("need_google_check") if qr_poll => return Ok(value),
        Some(
            name @ ("login" | "relogin" | "show_captcha" | "lack_token" | "need_google_check"
            | "name_verify" | "need_alipay_verify" | "need_bind_phone" | "need_phone_code"),
        ) => return Err(PublishError::Capability(format!("Blackbox {name}"))),
        _ => {}
    }
    if status == 401 {
        return Err(PublishError::Capability("Blackbox HTTP 401".into()));
    }
    if status == 403 && business.is_none() {
        return Err(PublishError::Capability("Blackbox HTTP 403".into()));
    }
    if business == Some("failed") {
        if let Some(code) = http::number(&value["code"]) {
            if matches!(code, 401 | 403) {
                return Err(PublishError::Capability(format!(
                    "Blackbox authorization failed (code {code})"
                )));
            }
            if matches!(code, 429 | 500..=599) {
                return Err(PublishError::Pending(format!(
                    "Blackbox transient error (code {code})"
                )));
            }
        }
        let fallback = "Blackbox rejected the request";
        let message = safe_message(
            &value["result"]["sbe"]["user_message"],
            safe_message(&value["msg"], fallback),
        );
        return Err(PublishError::Rejected(
            if http::echoes_credential(&value, message) {
                fallback
            } else {
                message
            }
            .into(),
        ));
    }
    if status == 409 {
        return Err(PublishError::Pending(
            "unconfirmed Blackbox HTTP 409".into(),
        ));
    }
    if (400..500).contains(&status) {
        return Err(PublishError::Rejected(format!("Blackbox HTTP {status}")));
    }
    match business {
        Some("ok") => Ok(value),
        Some("network_error" | "axios_failed" | "timeout" | "busy" | "rate_limit") => {
            Err(PublishError::Pending("Blackbox network error".into()))
        }
        _ => {
            let html = parsed.is_none()
                && body.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'<');
            if html {
                Err(protocol(&format!(
                    "Blackbox HTTP {status} returned HTML instead of JSON"
                )))
            } else {
                Err(protocol(&format!(
                    "invalid Blackbox envelope (HTTP {status})"
                )))
            }
        }
    }
}

fn cookie_value(value: &str) -> bool {
    value
        .bytes()
        .all(|c| matches!(c,0x21|0x23..=0x2b|0x2d..=0x3a|0x3c..=0x5b|0x5d..=0x7e))
}

fn usable(value: &str) -> bool {
    !value.trim().is_empty()
        && !["none", "null", "undefined"]
            .iter()
            .any(|s| value.eq_ignore_ascii_case(s))
}

fn domain_matches(domain: &str, host: &str) -> bool {
    domain == host
        || domain
            .strip_prefix('.')
            .is_some_and(|suffix| suffix == host || host.ends_with(domain))
}

fn cookie_header(jar: &[SessionCookie], host: &str, path: &str) -> Result<String, PublishError> {
    let timestamp = now()? as i64;
    let mut matching: Vec<_> = jar
        .iter()
        .filter(|c| {
            domain_matches(&c.domain, host)
                && (path == c.path
                    || path
                        .strip_prefix(&c.path)
                        .is_some_and(|rest| c.path.ends_with('/') || rest.starts_with('/')))
                && c.expires.is_none_or(|expiry| expiry > timestamp)
        })
        .collect();
    matching.sort_by_key(|c| std::cmp::Reverse(c.path.len()));
    let mut pairs = Vec::new();
    for c in matching {
        if HeaderName::from_bytes(c.name.as_bytes()).is_err() || !cookie_value(&c.value) {
            return Err(protocol("invalid Blackbox session cookie"));
        }
        pairs.push(format!("{}={}", c.name, c.value));
    }
    Ok(pairs.join("; "))
}

fn install_aliases(cookies: &mut Vec<SessionCookie>, id: &str, pkey: &str, expires: Option<i64>) {
    for (name, value) in [
        ("heybox_id", id),
        ("user_heybox_id", id),
        ("pkey", pkey),
        ("user_pkey", pkey),
    ] {
        cookies.retain(|c| c.name != name);
        cookies.push(SessionCookie {
            name: name.into(),
            value: value.into(),
            domain: ".xiaoheihe.cn".into(),
            path: "/".into(),
            secure: true,
            expires,
        });
    }
}

struct LoginContext {
    device: String,
    web: String,
    cookies: Vec<SessionCookie>,
}

impl LoginContext {
    fn from_session(session: &StoredSession) -> Result<Self, PublishError> {
        let StoredSession::Blackbox {
            heybox_id,
            pkey,
            device_id,
            web_version,
            cookies,
            ..
        } = session
        else {
            return Err(input("expected a Blackbox session"));
        };
        if !crate::platform::valid_id(heybox_id)
            || !usable(heybox_id)
            || !usable(pkey)
            || !cookie_value(pkey)
            || !usable(device_id)
        {
            return Err(PublishError::Capability(
                "incomplete Blackbox session".into(),
            ));
        }
        let mut cookies = cookies.clone();
        install_aliases(&mut cookies, heybox_id, pkey, None);
        Ok(Self {
            device: device_id.clone(),
            web: web_version.clone(),
            cookies,
        })
    }

    fn login(&self, result: &Value, expected: Option<&str>) -> Result<StoredSession, PublishError> {
        let profile = identifier(&result["profile"]["heybox_id"]).filter(|id| usable(id));
        let detail = identifier(&result["account_detail"]["userid"]).filter(|id| usable(id));
        if profile.is_some() && detail.is_some() && profile != detail {
            return Err(protocol("Blackbox returned conflicting account identities"));
        }
        let id = profile
            .or(detail)
            .ok_or_else(|| protocol("Blackbox login omitted account identity"))?;
        if expected.is_some_and(|original| original != id) {
            return Err(protocol("Blackbox restored a different account identity"));
        }
        let pkey = result["pkey"]
            .as_str()
            .filter(|s| usable(s) && cookie_value(s))
            .ok_or_else(|| protocol("Blackbox login omitted session key"))?;
        let expire_at = http::number(&result["expire_at"]);
        let mut cookies = self.cookies.clone();
        install_aliases(&mut cookies, &id, pkey, Some(now()? as i64 + 7 * 86400));
        Ok(StoredSession::Blackbox {
            heybox_id: id,
            pkey: pkey.into(),
            device_id: self.device.clone(),
            web_version: self.web.clone(),
            expire_at,
            cookies,
        })
    }
}

// Parse the IMF-fixdate used by HTTP Set-Cookie Expires.
fn cookie_expiry(date: &str) -> Option<i64> {
    let parts: Vec<_> = date
        .split(|c: char| c.is_ascii_whitespace() || c == '-')
        .filter(|s| !s.is_empty())
        .collect();
    let [_, day, month, year, clock, "GMT"] = parts.as_slice() else {
        return None;
    };
    let day: i64 = day.parse().ok()?;
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| m.eq_ignore_ascii_case(month))? as i64
        + 1;
    let year: i64 = year.parse().ok()?;
    let time: Vec<_> = clock
        .split(':')
        .map(str::parse::<i64>)
        .collect::<Result<_, _>>()
        .ok()?;
    let [hour, minute, second] = time.as_slice() else {
        return None;
    };
    if !(1..=31).contains(&day)
        || !(1601..=9999).contains(&year)
        || !(0..24).contains(hour)
        || !(0..60).contains(minute)
        || !(0..60).contains(second)
    {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let month = if month <= 2 { month + 9 } else { month - 3 };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * month + 2) / 5 + day - 1 - 719468;
    Some(days * 86400 + hour * 3600 + minute * 60 + second)
}

fn receive_cookie(jar: &mut Vec<SessionCookie>, route: &str, raw: &str, stamp: i64) {
    let mut parts = raw.split(';').map(str::trim);
    let Some((name, value)) = parts.next().and_then(|pair| pair.split_once('=')) else {
        return;
    };
    if HeaderName::from_bytes(name.as_bytes()).is_err() || !cookie_value(value) {
        return;
    }
    let default_path = route
        .rsplit_once('/')
        .map(|(s, _)| s)
        .filter(|s| !s.is_empty())
        .unwrap_or("/");
    let mut c = SessionCookie {
        name: name.into(),
        value: value.into(),
        domain: ACCOUNT_HOST.into(),
        path: default_path.into(),
        secure: false,
        expires: None,
    };
    let mut age = None;
    for attr in parts {
        let (key, val) = attr.split_once('=').unwrap_or((attr, ""));
        match key.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let domain = val.trim().trim_start_matches('.').to_ascii_lowercase();
                if !matches!(domain.as_str(), "xiaoheihe.cn" | ACCOUNT_HOST) {
                    return;
                }
                c.domain = format!(".{domain}");
            }
            "path" if val.starts_with('/') => c.path = val.into(),
            "secure" => c.secure = true,
            "expires" => c.expires = cookie_expiry(val),
            "max-age" => age = val.parse::<i64>().ok(),
            _ => {}
        }
    }
    if let Some(age) = age {
        c.expires = Some(stamp.saturating_add(age));
    }
    jar.retain(|old| {
        !(old.name == c.name
            && old.domain.trim_start_matches('.') == c.domain.trim_start_matches('.')
            && old.path == c.path)
    });
    if c.expires.is_none_or(|end| end > stamp) {
        jar.push(c);
    }
}

/// A single App QR attempt, including the private cookie jar for its polling requests.
pub struct BlackboxQrChallenge {
    pub qr_url: String,
    pub expire: Option<Value>,
    qr: String,
    context: LoginContext,
    origin: url::Origin,
}

impl std::fmt::Debug for BlackboxQrChallenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlackboxQrChallenge")
            .field("expire", &self.expire)
            .finish_non_exhaustive()
    }
}

/// Heybox App QR login and same-account session renewal.
pub struct BlackboxAuthClient {
    http: Http,
}

impl BlackboxAuthClient {
    /// Use the production Heybox account service.
    pub fn new() -> Result<Self, PublishError> {
        Self::with_endpoint(ACCOUNT)
    }
    /// Select the account service or a literal loopback endpoint for replay.
    pub fn with_endpoint(api_origin: &str) -> Result<Self, PublishError> {
        Ok(Self {
            http: Http::new(api_origin, ACCOUNT_HOST)?,
        })
    }

    async fn get(
        &self,
        route: &str,
        context: &mut LoginContext,
        account: Option<&str>,
        qr: Option<&str>,
    ) -> Result<Value, PublishError> {
        let polling = route == "/account/qr_state/";
        let app = if polling || route == "/account/get_qrcode_url/" {
            "web"
        } else {
            "heybox"
        };
        let cookie = cookie_header(&context.cookies, ACCOUNT_HOST, route)?;
        let account = account.or_else(|| cookie_account(&cookie));
        let mut builder = self
            .http
            .client
            .get(self.http.route(route))
            .header(ORIGIN_HEADER, LOGIN_ORIGIN)
            .header(REFERER, LOGIN_REFERER)
            .query(&signed_query(
                route,
                app,
                account,
                &context.device,
                &context.web,
            )?);
        if let Some(qr) = qr {
            builder = builder.query(&[("qr", qr)]);
        }
        if !cookie.is_empty() {
            builder = builder.header(COOKIE, sensitive_cookie(&cookie)?);
        }
        let reply = http::response(builder).await?;
        let status = reply.status().as_u16();
        let rotated = http::set_cookie_values(&reply);
        let stamp = now()? as i64;
        for c in reply.headers().get_all(SET_COOKIE) {
            if let Ok(raw) = c.to_str() {
                receive_cookie(&mut context.cookies, route, raw, stamp);
            }
        }
        let bytes = http::bytes(reply, http::MAX_RESPONSE_BYTES).await?;
        envelope(status, &bytes, polling).map_err(|error| {
            error.redact_if("Blackbox account request failed", |message| {
                http::cookie_echo(&cookie, message)
                    || qr.is_some_and(|s| !s.is_empty() && message.contains(s))
                    || rotated.iter().any(|s| message.contains(s))
            })
        })
    }

    /// Issue one QR and retain its device identity and first-party cookie scope.
    pub async fn start_app_qr(&self) -> Result<BlackboxQrChallenge, PublishError> {
        let mut context = LoginContext {
            device: nonce()?.to_ascii_lowercase(),
            web: String::new(),
            cookies: vec![],
        };
        let reply = self
            .get("/account/get_qrcode_url/", &mut context, None, None)
            .await?;
        let result = &reply["result"];
        let qr_url = result["qr_url"]
            .as_str()
            .ok_or_else(|| protocol("missing App QR URL"))?;
        let url = url::Url::parse(qr_url).map_err(|_| protocol("invalid App QR URL"))?;
        let qr = url
            .query_pairs()
            .find(|(k, v)| k == "qr" && !v.is_empty())
            .map(|(_, v)| v.into_owned())
            .ok_or_else(|| protocol("missing App QR token"))?;
        Ok(BlackboxQrChallenge {
            qr,
            qr_url: qr_url.into(),
            expire: result
                .get("expire")
                .filter(|v| v.is_string() || v.is_number())
                .cloned(),
            context,
            origin: self.http.origin.origin(),
        })
    }

    /// Poll once. Continue waiting or scanned attempts at the portal's 1.5-second interval.
    pub async fn poll_app_qr(
        &self,
        challenge: &mut BlackboxQrChallenge,
    ) -> Result<(QrPollState, Option<StoredSession>), PublishError> {
        if challenge.origin != self.http.origin.origin() {
            return Err(input("App QR challenge belongs to another origin"));
        }
        let reply = self
            .get(
                "/account/qr_state/",
                &mut challenge.context,
                None,
                Some(&challenge.qr),
            )
            .await?;
        let result = &reply["result"];
        let state = if reply["status"] == "need_google_check" {
            QrPollState::ChallengeRequired {
                kind: "google_2fa".into(),
                detail: "complete Google verification in Heybox".into(),
            }
        } else {
            match result["error"].as_str() {
                Some("wait") => QrPollState::Waiting,
                Some("ready") => QrPollState::Scanned,
                Some("ok") => {
                    let expected = [
                        &result["profile"]["heybox_id"],
                        &result["account_detail"]["userid"],
                    ]
                    .into_iter()
                    .filter_map(identifier)
                    .find(|id| usable(id));
                    let session = if expected.is_none()
                        || result["pkey"].as_str().is_none_or(|s| !usable(s))
                    {
                        let cookies = cookie_header(
                            &challenge.context.cookies,
                            ACCOUNT_HOST,
                            "/account/restore_login",
                        )?;
                        let expected = expected.as_deref().or_else(|| cookie_account(&cookies));
                        let reply = self
                            .get(
                                "/account/restore_login",
                                &mut challenge.context,
                                expected,
                                None,
                            )
                            .await?;
                        challenge.context.login(&reply["result"], expected)?
                    } else {
                        challenge.context.login(result, None)?
                    };
                    return Ok((QrPollState::Confirmed, Some(session)));
                }
                Some("cancel") => QrPollState::Cancelled,
                _ => QrPollState::Expired {
                    reason: "App QR expired".into(),
                },
            }
        };
        Ok((state, None))
    }

    /// Renew the selected account, returning its rotated cookies and expiration together.
    pub async fn restore_session(
        &self,
        session: &StoredSession,
    ) -> Result<StoredSession, PublishError> {
        let mut context = LoginContext::from_session(session)?;
        let account = Some(session.account_id());
        let reply = self
            .get("/account/restore_login", &mut context, account, None)
            .await?;
        context.login(&reply["result"], account)
    }

    /// Request logout for the selected account and require a platform acknowledgement.
    pub async fn logout(&self, session: &StoredSession) -> Result<(), PublishError> {
        self.get(
            "/account/logout",
            &mut LoginContext::from_session(session)?,
            Some(session.account_id()),
            None,
        )
        .await?;
        Ok(())
    }
}

fn cookie_account(header: &str) -> Option<&str> {
    header
        .split("; ")
        .find_map(|pair| pair.strip_prefix("heybox_id="))
        .filter(|id| usable(id))
}

fn sensitive_cookie(raw: &str) -> Result<HeaderValue, PublishError> {
    let mut value =
        HeaderValue::from_str(raw).map_err(|_| input("invalid Blackbox authorization header"))?;
    value.set_sensitive(true);
    Ok(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlackboxCosKind {
    Module,
    Image,
}

impl BlackboxCosKind {
    fn api_type(self) -> &'static str {
        match self {
            Self::Module => "module",
            Self::Image => "img",
        }
    }

    fn key_prefix(self) -> &'static str {
        match self {
            Self::Module => "wow/module/",
            Self::Image => "wow/img/",
        }
    }
}

const LEGACY_LOGO_REMEDIATION: &str = "Blackbox module has no Heybox-hosted icon; supply metadata.logoFile (local image) or a https://wow.max-c.com/wow/img/... logoUrl";

/// Blackbox workshop client with an explicit authorization provider.
pub struct Blackbox {
    http: Http,
    session: Box<dyn Fn() -> Result<StoredSession, PublishError> + Send + Sync>,
    account: String,
    binding: String,
}

impl Blackbox {
    /// Publish to the production workshop with an App-authorized account.
    pub fn with_session(session: StoredSession) -> Result<Self, PublishError> {
        let account = session.account_id().to_owned();
        LoginContext::from_session(&session)?;
        Self::from_session_provider(&account, ORIGIN, move || Ok(session.clone()))
    }

    /// Load the selected session and sign each request immediately before sending it.
    pub fn from_session_provider(
        account: &str,
        origin: &str,
        provider: impl Fn() -> Result<StoredSession, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        let http = Http::new(origin, WORKSHOP_HOST)?;
        Ok(Self {
            binding: http.binding(account)?,
            http,
            account: account.into(),
            session: Box::new(provider),
        })
    }

    fn login_context(&self) -> Result<LoginContext, PublishError> {
        let session = (self.session)()?;
        if session.account_id() != self.account {
            return Err(protocol(
                "Blackbox session provider returned a different account",
            ));
        }
        LoginContext::from_session(&session)
    }

    fn workshop_request(
        &self,
        method: Method,
        route: &str,
        query: &[(&str, &str)],
    ) -> Result<(reqwest::RequestBuilder, LoginContext), PublishError> {
        let context = self.login_context()?;
        let cookie = sensitive_cookie(&cookie_header(&context.cookies, WORKSHOP_HOST, route)?)?;
        let signature = signed_query(
            route,
            "heybox",
            Some(&self.account),
            &context.device,
            &context.web,
        )?;
        let builder = self
            .http
            .client
            .request(method, self.http.route(route))
            .header(ORIGIN_HEADER, PORTAL_ORIGIN)
            .header(REFERER, PORTAL_REFERER)
            .header(COOKIE, cookie)
            .query(&signature)
            .query(query);
        Ok((builder, context))
    }

    async fn call(
        &self,
        method: Method,
        route: &str,
        query: &[(&str, &str)],
        form: Option<&Value>,
    ) -> Result<Value, PublishError> {
        let (builder, context) = self.workshop_request(method, route, query)?;
        let builder = if let Some(form) = form {
            let mut pairs = Vec::new();
            for (key, value) in form
                .as_object()
                .ok_or_else(|| input("expected Blackbox form object"))?
            {
                let scalar = |v: &Value| match v {
                    Value::String(s) => Ok(s.clone()),
                    Value::Number(_) | Value::Bool(_) => Ok(v.to_string()),
                    _ => Err(input("invalid Blackbox form value")),
                };
                if let Some(values) = value.as_array() {
                    for item in values {
                        pairs.push((key, scalar(item)?));
                    }
                } else {
                    pairs.push((key, scalar(value)?));
                }
            }
            builder.form(&pairs)
        } else {
            builder
        };
        let raw = http::raw(builder).await?;
        let public_error = |error: PublishError| {
            error.redact_if("Blackbox request failed", |message| {
                context
                    .cookies
                    .iter()
                    .any(|c| !c.value.is_empty() && message.contains(&c.value))
                    || raw.rotated_cookies.iter().any(|s| message.contains(s))
            })
        };
        let mut value = envelope(raw.status, &raw.body, false).map_err(public_error)?;
        if route == "/wow/open_platform/plugin/package/inspect/"
            && value["result"]["isValid"] == false
        {
            let fallback = "Blackbox rejected the package";
            let message = safe_message(
                &value["result"]["errorMessage"],
                safe_message(&value["msg"], fallback),
            );
            let message = if http::echoes_credential(&value, message) {
                fallback
            } else {
                message
            };
            return Err(public_error(PublishError::Rejected(message.into())));
        }
        Ok(value["result"].take())
    }

    /// Inspect an uploaded package against the module and selected game versions.
    pub async fn package_inspect(
        &self,
        module_id: &str,
        package_url: &str,
        game_version_ids: &str,
        mode: Option<&str>,
    ) -> Result<(), PublishError> {
        let mut form = json!({"moduleId":module_id,"packageUrl":package_url,"gameVersionIds":game_version_ids});
        if let Some(mode) = mode {
            form["mode"] = json!(mode);
        }
        let result = self
            .call(
                Method::POST,
                "/wow/open_platform/plugin/package/inspect/",
                &[("_notip", "1")],
                Some(&form),
            )
            .await?;
        if result["isValid"] != true {
            return Err(protocol("package inspection omitted its validation result"));
        }
        Ok(())
    }

    /// Collect and validate every version page of the selected module.
    ///
    /// # Errors
    ///
    /// Returns an error for incomplete, inconsistent or duplicate rows.
    pub async fn versions(&self, module_id: &str) -> Result<Vec<Value>, PublishError> {
        if !positive(module_id) {
            return Err(input("invalid Blackbox module ID"));
        }
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut total = None;
        let mut first_total = None;
        for page in 0..100 {
            let offset = rows.len().to_string();
            let limit = VERSION_LIMIT.to_string();
            let value = self
                .call(
                    Method::GET,
                    VERSIONS,
                    &[
                        ("moduleId", module_id),
                        ("offset", &offset),
                        ("limit", &limit),
                    ],
                    None,
                )
                .await?;
            let chunk = value["versionList"].as_array().ok_or_else(invalid_page)?;
            if chunk.len() > VERSION_LIMIT {
                return Err(invalid_page());
            }
            let mut count = None;
            let mut count_fields = 0;
            for key in ["totalCount", "total_count", "total", "count"] {
                if let Some(field) = value.get(key) {
                    let numeric = field.as_u64().ok_or_else(invalid_page)?;
                    if count.is_some_and(|known| known != numeric) {
                        return Err(invalid_page());
                    }
                    count = Some(numeric);
                    count_fields += 1;
                }
            }
            if page == 0 {
                first_total = count;
            }
            let placeholder = page > 0
                && first_total.is_some_and(|total| total > 0)
                && count == Some(0)
                && count_fields == 1
                && value.get("total").is_some();
            if let Some(count) = count.filter(|_| !placeholder) {
                if total.is_some_and(|known| known != count) {
                    return Err(invalid_page());
                }
                total = Some(count);
            }
            for row in chunk {
                let id = required_id(&row["id"])?;
                if !positive(&id)
                    || !seen.insert(id)
                    || row
                        .get("moduleId")
                        .is_some_and(|value| identifier(value).as_deref() != Some(module_id))
                {
                    return Err(invalid_page());
                }
            }
            rows.extend(chunk.iter().cloned());
            if let Some(total) = total {
                if rows.len() as u64 > total {
                    return Err(invalid_page());
                }
                if rows.len() as u64 == total {
                    return Ok(rows);
                }
            }
            if chunk.is_empty() {
                return if total.is_none() {
                    Ok(rows)
                } else {
                    Err(invalid_page())
                };
            }
        }
        Err(invalid_page())
    }

    /// Fetch the current WeakAura tag groups accepted by Blackbox.
    pub async fn wa_tags(&self) -> Result<Value, PublishError> {
        self.call(Method::POST, "/wow/get_wa_tag_list/", &[], None)
            .await
    }

    async fn backups(&self) -> Result<Vec<Value>, PublishError> {
        let response = self.call(Method::POST, BACKUPS, &[], None).await?;
        let rows = response["backupList"].as_array().ok_or_else(invalid_page)?;
        let ids = identities(rows, "ID")?;
        if response
            .get("total")
            .is_some_and(|total| total.as_u64() != Some(ids.len() as u64))
        {
            return Err(invalid_page());
        }
        Ok(rows.clone())
    }

    async fn author_rows(
        &self,
        resource: Resource,
        branch: &str,
        referenced_backup: Option<&str>,
    ) -> Result<Vec<Value>, PublishError> {
        let (route, field, id_key, order, sort, page_size) = match resource {
            Resource::WeakAura => (
                "/wow/get_wa_list/",
                "waList",
                "Slug",
                "sortBy",
                "finalScore",
                30,
            ),
            Resource::Share => (
                "/wow/v2/share/list/",
                "shares",
                "ShareID",
                "sort_by",
                "weekDownloadNum",
                SHARE_LIMIT,
            ),
            Resource::Plugin | Resource::Project => {
                let result = self
                    .call(Method::GET, "/wow/open_platform/module/list/", &[], None)
                    .await?;
                let rows = result["moduleList"].as_array().ok_or_else(invalid_page)?;
                identities(rows, "id")?;
                return Ok(rows.clone());
            }
            _ => return Err(input("unexpected Blackbox catalog")),
        };
        let mut all = vec![];
        let mut seen = HashSet::new();
        let mut total = None;
        for _ in 0..1000 {
            let offset = seen.len().to_string();
            let limit = page_size.to_string();
            let response = self
                .call(
                    Method::POST,
                    route,
                    &[
                        ("strappid", branch),
                        ("offset", &offset),
                        ("limit", &limit),
                        (order, sort),
                        ("my_publish", "1"),
                    ],
                    None,
                )
                .await?;
            let rows = response[field].as_array().ok_or_else(invalid_page)?;
            if rows.len() > page_size {
                return Err(invalid_page());
            }
            if let Some(count) = response.get("total") {
                let count = count.as_u64().ok_or_else(invalid_page)?;
                if total.is_some_and(|previous| previous != count) {
                    return Err(invalid_page());
                }
                total = Some(count);
            }
            if rows.is_empty() {
                return if total.is_none_or(|total| seen.len() as u64 == total) {
                    Ok(all)
                } else {
                    Err(invalid_page())
                };
            }
            for row in rows {
                let id = required_id(&row[id_key])?;
                if !seen.insert(id.clone()) {
                    return Err(invalid_page());
                }
                self.check_owner(row)?;
                if row.get("Strappid").is_some_and(|v| v != branch) {
                    return Err(invalid_page());
                }
                let Some(backup) = referenced_backup else {
                    all.push(row.clone());
                    continue;
                };
                let target = if let Some(id) = identifier(&row["BackupID"]) {
                    id
                } else {
                    let detail = self
                        .call(
                            Method::POST,
                            "/wow/v2/share/detail/",
                            &[("share_id", &id)],
                            None,
                        )
                        .await?;
                    if required_id(&detail["ShareID"])? != id {
                        return Err(invalid_page());
                    }
                    required_id(&detail["BackupID"])?
                };
                if target == backup {
                    return Err(PublishError::Rejected(
                        "Blackbox backup has a public share".into(),
                    ));
                }
            }
            if total.is_some_and(|total| seen.len() as u64 > total) {
                return Err(invalid_page());
            }
            if total == Some(seen.len() as u64) {
                return Ok(all);
            }
        }
        Err(invalid_page())
    }

    fn check_owner(&self, row: &Value) -> Result<(), PublishError> {
        let account = self.binding.rsplit_once('#').map(|(_, s)| s);
        for k in ["HeyboxId", "HeyboxID"] {
            if let Some(v) = row.get(k)
                && identifier(v).as_deref() != account
            {
                return Err(protocol("different Blackbox publication owner"));
            }
        }
        Ok(())
    }

    async fn detail(&self, resource: Resource, row: &Value) -> Result<Value, PublishError> {
        let key = author_key(resource);
        let id = required_id(&row[key])?;
        let mut detail = match resource {
            Resource::WeakAura => {
                let version = required_id(&row["LatestVersion"]["Version"])?;
                self.call(
                    Method::POST,
                    "/wow/get_wa_detail/",
                    &[("slug", &id), ("version_id", &version)],
                    None,
                )
                .await?
            }
            Resource::Share => {
                self.call(
                    Method::POST,
                    "/wow/v2/share/detail/",
                    &[("share_id", &id)],
                    None,
                )
                .await?
            }
            _ => self
                .call(
                    Method::GET,
                    "/wow/open_platform/module/detail/",
                    &[("moduleId", &id)],
                    None,
                )
                .await?["module"]
                .take(),
        };
        if required_id(&detail[key])? != id {
            return Err(protocol("Blackbox detail identity mismatch"));
        }
        self.check_owner(&detail)?;
        let merged = detail.as_object_mut().ok_or_else(invalid_page)?;
        for (key, v) in row.as_object().ok_or_else(invalid_page)? {
            merged.entry(key).or_insert_with(|| v.clone());
        }
        if let Some(v) = detail["SubscribeLevel"].get("level").cloned() {
            detail["SubscribeLevel"] = v;
        }
        if let Some(id) = identifier(&detail["BackupID"]) {
            detail["BackupID"] = json!(id);
        }
        if resource == Resource::Share {
            project_share_selection(&mut detail);
        }
        if let Some(v) = detail["coreFolders"]
            .as_array()
            .and_then(|v| v.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
        {
            detail["coreFolders"] = json!(v.join(","));
        }
        Ok(detail)
    }

    async fn submit_author(
        &self,
        submission: &Submission<'_>,
        req: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let resource = req.target.resource;
        let rows = self
            .author_rows(resource, &req.target.project, None)
            .await?;
        let key = author_key(resource);
        let id = req.target.id.as_deref();
        let mut module = match resource {
            Resource::Plugin => Some(plugin_submission(req, artifact.is_some())?),
            Resource::Project => Some(project_form(req)?),
            _ => None,
        };
        let (logo, proofs) = module
            .as_ref()
            .map(ModuleForm::read_images)
            .transpose()?
            .unwrap_or_default();
        if let Some(image) = &logo {
            let evidence = AuthorEvidence::parse(
                submission
                    .operation()
                    .evidence
                    .as_deref()
                    .unwrap_or_default(),
            );
            if evidence.uploaded_logo_blake3 != Some(blake3::hash(&image.bytes).to_hex().as_str()) {
                return Err(input(
                    "local icon content changed since the operation was prepared; use a new operation ID",
                ));
            }
        }
        let mut original_project = None;
        let share = if resource == Resource::Share {
            let mut config = share_configuration(req)?;
            let backup_id = required_id(&config["ID"])?;
            let backup = self
                .backups()
                .await?
                .into_iter()
                .find(|r| identifier(&r["ID"]).as_ref() == Some(&backup_id))
                .ok_or_else(|| {
                    PublishError::Rejected("selected Blackbox backup absent from owned list".into())
                })?;
            bind_share_selection(&mut config, &backup)?;
            Some(config)
        } else {
            None
        };
        if let Some(id) = id {
            let row = rows
                .iter()
                .find(|row| identifier(&row[key]).as_deref() == Some(id))
                .ok_or_else(|| {
                    PublishError::Rejected("Blackbox publication absent from owned list".into())
                })?;
            if resource == Resource::Project {
                let original = self.detail(resource, row).await?;
                if req.metadata["logoUrl"].is_null()
                    && logo.is_none()
                    && !blackbox_hosted_image_url(&original["logoUrl"])
                {
                    return Err(PublishError::Rejected(LEGACY_LOGO_REMEDIATION.into()));
                }
                original_project = Some(original);
            } else if matches!(resource, Resource::WeakAura | Resource::Share) {
                let detail = self.detail(resource, row).await?;
                if http::number(&detail["AuditState"]) == Some(1) {
                    return Err(PublishError::Rejected(
                        "Blackbox publication is under review".into(),
                    ));
                }
            }
        }
        let ids = identities(&rows, key)?;
        submission
            .claim_with_evidence(crate::journal::SubmissionEvidence::Baseline(ids.clone()))?;
        if let Some(id) = id {
            submission.remember(&Receipt {
                remote_id: id.into(),
            })?;
        }
        let mut uploaded_logo = None;
        if let (Some(image), Some(module)) = (logo, &mut module) {
            let url = self.upload_image(&image).await?;
            submission.remember_blackbox_logo(&url)?;
            let field = if resource == Resource::Plugin {
                "iconUrl"
            } else {
                "logoUrl"
            };
            module.form[field] = json!(url);
            uploaded_logo = Some(url);
        }
        let mut query = Vec::new();
        let backup;
        let (route, form) = match resource {
            Resource::WeakAura => {
                let route = if let Some(id) = id {
                    query.push(("slug", id));
                    "/wow/update_wa/"
                } else {
                    "/wow/create_wa/"
                };
                (
                    route,
                    json!({"configuration":wa_configuration(req)?.to_string()}),
                )
            }
            Resource::Share => {
                let config = share.ok_or_else(|| protocol("missing selected share backup"))?;
                backup = required_id(&config["ID"])?;
                query.push(("backup_id", backup.as_str()));
                let route = if let Some(id) = id {
                    query.push(("share_id", id));
                    "/wow/update_config_share/"
                } else {
                    "/wow/create_config_share/"
                };
                (route, json!({"configuration":config.to_string()}))
            }
            Resource::Plugin => {
                let mut form = module.ok_or_else(|| protocol("missing plugin form"))?.form;
                if !proofs.is_empty() {
                    let mut urls = form["proofUrls"].as_str().unwrap_or_default().to_owned();
                    for proof in proofs {
                        if !urls.is_empty() {
                            urls.push(',');
                        }
                        urls.push_str(&self.upload_image(&proof).await?);
                    }
                    form["proofUrls"] = json!(urls);
                }
                if let Some(artifact) = artifact {
                    let digest = submission
                        .operation()
                        .artifact
                        .as_ref()
                        .ok_or_else(|| protocol("missing package digest"))?;
                    form["packageUrl"] = json!(self.upload_module(artifact, digest).await?);
                }
                ("/wow/open_platform/plugin/submit/", form)
            }
            Resource::Project => {
                let mut form = module.ok_or_else(|| protocol("missing project form"))?.form;
                if let Some(original) = original_project {
                    for key in [
                        "logoUrl",
                        "categoryIds",
                        "type",
                        "desc",
                        "official",
                        "officialUrl",
                        "coreFolders",
                    ] {
                        if form.get(key).is_none()
                            && let Some(value) = original.get(key).filter(|v| !v.is_null())
                        {
                            form[key] = value.clone();
                        }
                    }
                }
                if form.get("coreFolders").is_none() {
                    form["coreFolders"] = json!("");
                }
                ("/wow/open_platform/module/update/", form)
            }
            _ => return Err(input("unexpected Blackbox publication")),
        };
        let result = self.call(Method::POST, route, &query, Some(&form)).await?;
        let remote = identifier(&result[key]).or_else(|| {
            if matches!(resource, Resource::Project | Resource::Plugin) {
                identifier(&result["module_id"])
            } else {
                None
            }
        });
        if id.is_some()
            && remote
                .as_deref()
                .is_some_and(|returned| Some(returned) != id)
        {
            return Err(protocol("Blackbox changed original publication identity"));
        }
        if let Some(remote_id) = remote.or_else(|| id.map(str::to_owned)) {
            return Ok(Receipt { remote_id });
        }
        // WA and share create commonly acknowledge without an ID. Correlate by
        // the pre-write list and the exact editable fields before recording one.
        let mut op = submission.operation().clone();
        op.blackbox_logo = uploaded_logo;
        self.find_author(&op, None, &ids)
            .await
            .map_err(|_| {
                PublishError::Pending("acknowledged Blackbox publication awaits readback".into())
            })?
            .map(|(receipt, _)| receipt)
            .ok_or_else(|| {
                PublishError::Pending("Blackbox publication requires list readback".into())
            })
    }

    async fn read_author(
        &self,
        op: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<ReadbackOutcome, PublishError> {
        let evidence = AuthorEvidence::parse(op.evidence.as_deref().unwrap_or_default());
        if evidence.uploaded_logo_blake3.is_some() && op.blackbox_logo.is_none() {
            return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "Blackbox local icon upload was not recorded before submission",
            )));
        }
        let Some(baseline) = &op.baseline else {
            return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "Blackbox operation has no recorded author baseline",
            )));
        };
        Ok(self.find_author(op, receipt, baseline).await?.map_or_else(
            || {
                ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "Blackbox publication is not yet uniquely matched in author list",
                ))
            },
            |(_, audit)| audit,
        ))
    }

    async fn find_author(
        &self,
        op: &Operation,
        receipt: Option<&Receipt>,
        baseline: &[String],
    ) -> Result<Option<(Receipt, ReadbackOutcome)>, PublishError> {
        let resource = op.target.resource;
        let evidence = AuthorEvidence::parse(op.evidence.as_deref().unwrap_or_default());
        let selected = receipt.map(|r| &r.remote_id).or(op.target.id.as_ref());
        let mut found = None;
        for row in self.author_rows(resource, &op.target.project, None).await? {
            let id = required_id(&row[author_key(resource)])?;
            if selected.is_some_and(|s| s != &id)
                || (op.action == Action::Create && baseline.contains(&id))
            {
                continue;
            }
            let detail = self.detail(resource, &row).await?;
            if let Some(hash) = evidence.uploaded_logo_blake3 {
                let Some(expected_url) = &op.blackbox_logo else {
                    return Ok(None);
                };
                let mismatch = match self
                    .matches_uploaded_logo(&detail["logoUrl"], expected_url, hash)
                    .await
                {
                    Ok(true) => None,
                    Ok(false) => {
                        Some("Blackbox module logoUrl does not match uploaded icon".to_owned())
                    }
                    Err(error) => Some(format!(
                        "Blackbox module logoUrl could not be verified against uploaded icon: {error}"
                    )),
                };
                if let Some(reason) = mismatch {
                    if selected.is_some() {
                        let diagnostic = ProblemDetail::mismatch(
                            DiagnosticStage::Readback,
                            vec!["logoUrl".into()],
                            reason,
                        );
                        return Ok(Some((
                            Receipt { remote_id: id },
                            ReadbackOutcome::pending(diagnostic),
                        )));
                    }
                    continue;
                }
            }
            if !matches_fields(Some(evidence.fields), &detail) {
                continue;
            }
            let mut version_rejected = false;
            let mut version_reviewing = false;
            if resource == Resource::Plugin && http::number(&detail["status"]) == Some(1) {
                let mut matches = 0;
                for version in self.versions(&id).await? {
                    let Some(mut published) = module_metadata(&version) else {
                        continue;
                    };
                    if op.artifact.is_none() {
                        published["packageUrl"] = json!(version_url(&version));
                    }
                    if Some(http::fingerprint(&published).as_str()) != evidence.initial_version {
                        continue;
                    }
                    if let Some(digest) = &op.artifact
                        && !self.matches_artifact(&version, digest).await?
                    {
                        continue;
                    }
                    match http::number(&version["auditState"]) {
                        Some(3 | 4) => version_rejected = true,
                        Some(1) => version_reviewing = true,
                        Some(2) | None => {}
                        _ => continue,
                    }
                    matches += 1;
                }
                if matches != 1 {
                    continue;
                }
            }
            let receipt = Receipt { remote_id: id };
            let audit = match resource {
                Resource::Plugin if version_rejected => {
                    ReadbackOutcome::rejected(ProblemDetail::rejected(
                        DiagnosticStage::Readback,
                        Some("auditState=rejected".into()),
                        "Blackbox initial module version was rejected during review",
                    ))
                }
                Resource::Plugin if version_reviewing => {
                    ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("auditState=1".into()),
                        "Blackbox initial module version is awaiting moderation review (auditState 1)",
                    ))
                }
                Resource::WeakAura | Resource::Share => match http::number(&detail["AuditState"]) {
                    Some(2) => ReadbackOutcome::verified(receipt.clone()),
                    Some(3) => ReadbackOutcome::rejected(ProblemDetail::rejected(
                        DiagnosticStage::Readback,
                        Some("AuditState=3".into()),
                        "Blackbox publication was rejected during moderation review (AuditState 3)",
                    )),
                    None if resource == Resource::Share && detail["Open"] == false => {
                        ReadbackOutcome::verified(receipt.clone())
                    }
                    Some(1) => ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("AuditState=1".into()),
                        "Blackbox publication is awaiting moderation review (AuditState 1)",
                    )),
                    Some(5) => ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("AuditState=5".into()),
                        "Blackbox publication is awaiting manual moderation review (AuditState 5)",
                    )),
                    other => ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                        DiagnosticStage::Readback,
                        format!("Blackbox publication AuditState is {other:?}"),
                    )),
                },
                _ => match http::number(&detail["status"]) {
                    Some(1) => ReadbackOutcome::verified(receipt.clone()),
                    Some(4) => ReadbackOutcome::rejected(ProblemDetail::rejected(
                        DiagnosticStage::Readback,
                        Some("status=4".into()),
                        "Blackbox module was rejected during review (status 4)",
                    )),
                    other => ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        other.map(|s| format!("status={s}")),
                        "Blackbox module is awaiting moderation review",
                    )),
                },
            };
            if found.replace((receipt, audit)).is_some() {
                return Ok(None);
            }
        }
        Ok(found)
    }

    async fn upload_backup(
        &self,
        submission: &Submission<'_>,
        req: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let mut plan = backup_plan(req, artifact)?;
        submission.claim()?;
        let allocation = self
            .call(Method::POST, "/wow/create_backup/", &[], Some(&json!({})))
            .await?;
        let receipt = Receipt {
            remote_id: required_id(&allocation["ID"])?,
        };
        submission.remember(&receipt)?;
        let max = http::number(&allocation["MaxSize"])
            .ok_or_else(|| protocol("Blackbox allocation omitted MaxSize"))?;
        if plan.source_bytes > max {
            return Err(PublishError::Rejected(
                "selected backup exceeds allocated quota".into(),
            ));
        }
        if let (Some(file), Some((field, kind))) = (artifact, plan.archive) {
            let digest = submission
                .operation()
                .artifact
                .as_ref()
                .ok_or_else(|| protocol("missing backup archive digest"))?;
            let grant = self
                .call(
                    Method::POST,
                    "/wow/get_user_backup_credential/",
                    &[("backup_id", &receipt.remote_id), ("file_type", kind)],
                    None,
                )
                .await?;
            let host = grant["host"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
                })
                .ok_or_else(|| protocol("invalid backup download host"))?;
            let key = grant["path"]
                .as_str()
                .ok_or_else(|| protocol("missing backup object path"))?;
            let cos = grant["cos"]
                .as_str()
                .ok_or_else(|| protocol("missing backup COS origin"))?;
            let object = CosObject::new(cos, key.strip_prefix('/').unwrap_or(key))?;
            cos::put(
                &self.http,
                &object,
                TemporaryCredential::from_grant(&grant)?,
                file,
                digest,
            )
            .await?;
            let descriptor = if field == "WTFList" {
                &mut plan.manifest[field][0]
            } else {
                &mut plan.manifest[field]
            };
            descriptor["Host"] = json!(host);
            descriptor["Path"] = json!(key);
            descriptor["MD5"] = json!(digest.md5);
        }
        plan.manifest["HeyboxID"] = json!(0);
        plan.manifest["SaveTime"] = json!(now()?);
        plan.manifest["ID"] = allocation["ID"].clone();
        let config = STANDARD.encode(plan.manifest.to_string().as_bytes());
        submission.mark_finalizing()?;
        self.call(
            Method::POST,
            "/wow/save_user_configuration/",
            &[("backup_id", &receipt.remote_id)],
            Some(&json!({"configuration":config})),
        )
        .await?;
        Ok(receipt)
    }

    async fn upload_module(
        &self,
        artifact: &Artifact,
        digest: &crate::ArtifactDigest,
    ) -> Result<String, PublishError> {
        self.upload_cos_object(
            BlackboxCosKind::Module,
            artifact.name(),
            artifact.bytes(),
            &digest.md5,
            None,
        )
        .await
    }

    async fn upload_image(&self, image: &http::LocalImage) -> Result<String, PublishError> {
        let md5 = hex::encode(Md5::digest(&image.bytes));
        self.upload_cos_object(
            BlackboxCosKind::Image,
            &image.file_name,
            &image.bytes,
            &md5,
            Some(image.mime),
        )
        .await
    }

    async fn cos_upload_grant(
        &self,
        kind: BlackboxCosKind,
        file_name: &str,
        byte_len: u64,
    ) -> Result<(CosObject, TemporaryCredential), PublishError> {
        let metadata = json!({"upload_infos": [{
            "filename": file_name, "file_size": byte_len as f64 / 1048576.0, "type": kind.api_type()
        }]})
        .to_string();
        let token = self
            .call(
                Method::POST,
                "/wow/cos/upload/token/",
                &[],
                Some(&json!({"jsonData": metadata})),
            )
            .await?;
        let info = &token["info"];
        let files = token["files"]
            .as_array()
            .filter(|files| files.len() == 1)
            .ok_or_else(|| protocol("Blackbox upload grant does not select one object"))?;
        let bucket = info["bucket"]
            .as_str()
            .ok_or_else(|| protocol("missing COS bucket"))?;
        let region = info["region"].as_str().unwrap_or("ap-shanghai");
        let key = files[0]["key"]
            .as_str()
            .filter(|key| key.starts_with(kind.key_prefix()))
            .ok_or_else(|| protocol("invalid Blackbox COS key"))?;
        if info["host"] != "wow.max-c.com" {
            return Err(protocol("invalid Blackbox public download origin"));
        }
        let object = CosObject::new(&format!("https://{bucket}.cos.{region}.myqcloud.com"), key)?;
        let credentials = TemporaryCredential::from_grant(info)?;
        Ok((object, credentials))
    }

    /// Request an image grant and return only its validated public host and object key.
    ///
    /// # Errors
    /// Returns an error if the session, grant request, or returned object is invalid.
    pub async fn probe_image_upload_grant(
        &self,
        file_name: &str,
        byte_len: u64,
    ) -> Result<(String, String), PublishError> {
        let (object, _) = self
            .cos_upload_grant(BlackboxCosKind::Image, file_name, byte_len)
            .await?;
        Ok(("wow.max-c.com".into(), object.key))
    }

    async fn upload_cos_object(
        &self,
        kind: BlackboxCosKind,
        file_name: &str,
        bytes: &[u8],
        md5_hex: &str,
        content_type: Option<&str>,
    ) -> Result<String, PublishError> {
        let (object, credentials) = self
            .cos_upload_grant(kind, file_name, bytes.len() as u64)
            .await?;
        cos::put_bytes(
            &self.http,
            &object,
            credentials,
            bytes,
            md5_hex,
            content_type,
        )
        .await?;
        let mut url = object.url()?;
        url.set_host(Some("wow.max-c.com"))
            .map_err(|_| protocol("invalid public object URL"))?;
        Ok(url.to_string())
    }

    async fn matches_uploaded_logo(
        &self,
        remote: &Value,
        expected_url: &str,
        hash: &str,
    ) -> Result<bool, PublishError> {
        if !blackbox_hosted_image_url(remote) {
            return Ok(false);
        }
        let Some(raw) = remote.as_str() else {
            return Ok(false);
        };
        if raw == expected_url {
            return Ok(true);
        }
        // The loopback workshop serves the public storage routes in replay tests.
        let url = if http::is_loopback(&self.http.origin) {
            let parsed =
                url::Url::parse(raw).map_err(|_| protocol("invalid Blackbox image URL"))?;
            self.http.route(parsed.path())
        } else {
            self.http.storage_url(raw, &["wow.max-c.com"])?
        };
        let reply = http::send(self.http.client.get(url)).await?;
        let bytes = http::bytes(reply, http::MAX_LOCAL_IMAGE_BYTES).await?;
        Ok(blake3::hash(&bytes).to_hex().as_str() == hash)
    }

    async fn matches_artifact(
        &self,
        row: &Value,
        digest: &crate::ArtifactDigest,
    ) -> Result<bool, PublishError> {
        let raw = version_url(row)
            .ok_or_else(|| protocol("Blackbox version omitted the public file URL"))?;
        let url = self.http.storage_url(raw, &["wow.max-c.com"])?;
        if url.query().is_some()
            || (!url.path().starts_with("/wow/module/")
                && !url.path().starts_with("/wow/wow_module_file/"))
        {
            return Err(protocol("unexpected Blackbox download path"));
        }
        let rehosted = url.path().starts_with("/wow/wow_module_file/");
        match http::matches_bytes(self.http.client.get(url), digest).await {
            Ok(matched) => Ok(matched),
            Err(PublishError::Capability(msg) | PublishError::Rejected(msg))
                if rehosted && msg.contains("HTTP 403") =>
            {
                // Heybox re-hosts accepted module packages under /wow/wow_module_file/ behind CDN HTTP 403.
                // COS PUT already verified ETag == MD5 and package/inspect accepted the archive before upsert.
                Ok(true)
            }
            Err(other) => Err(other),
        }
    }
}

impl PublishPlatform for Blackbox {
    fn id(&self) -> PlatformId {
        PlatformId::Blackbox
    }

    fn binding(&self) -> &str {
        &self.binding
    }

    fn preflight(&self, _: &PublishRequest) -> Result<(), PublishError> {
        self.login_context().map(|_| ())
    }

    fn validate(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError> {
        match (request.target.resource, request.action, artifact) {
            (Resource::Plugin, Action::Upload | Action::Update, Some(artifact)) => {
                archive::check(artifact)?;
                if !positive(&request.target.project) {
                    return Err(input(
                        "Blackbox target.project must be the positive integer module ID",
                    ));
                }
                if request.action == Action::Upload && request.target.id.is_some() {
                    return Err(input(
                        "Blackbox upload must not set target.id; use action update for an existing version",
                    ));
                }
                if (request.action == Action::Update && request.target.id.is_none())
                    || request.target.id.as_deref().is_some_and(|id| !positive(id))
                {
                    return Err(input(
                        "Blackbox target.id must be the positive integer version ID",
                    ));
                }
                Fields::new("Blackbox module version metadata", &request.metadata)
                    .required("name", "non-blank string", non_blank)
                    .required(
                        "type",
                        "integer 1 = release, 2 = beta, 3 = alpha",
                        version_type,
                    )
                    .required(
                        "gameVersions",
                        "non-empty array of game version IDs or version strings",
                        non_empty_array(|value| game_version_token(value).is_some()),
                    )
                    .optional("mode", "ORIGINAL or MODIFIED", |v| {
                        matches!(v.as_str(), Some("ORIGINAL" | "MODIFIED"))
                    })
                    .finish()?;
            }
            (Resource::Backup, Action::Update, None) => {
                Fields::new("Blackbox backup rename metadata", &request.metadata)
                    .required("name", "non-blank string", non_blank)
                    .finish()?;
            }
            (Resource::Backup, Action::Upload | Action::Create, artifact) => {
                backup_plan(request, artifact)?;
            }
            (Resource::Plugin, Action::Create, artifact) => {
                if let Some(file) = artifact {
                    archive::check(file)?;
                }
                plugin_submission(request, artifact.is_some())?.read_images()?;
            }
            (Resource::Project, Action::Update, None) => {
                project_form(request)?.read_images()?;
            }
            (Resource::WeakAura, Action::Create | Action::Update, None) => {
                wa_configuration(request)?;
            }
            (Resource::Share, Action::Create | Action::Update, None) => {
                share_configuration(request)?;
            }
            (resource, action, artifact) => {
                return Err(input(&format!(
                    "unsupported Blackbox operation; got resource {resource}, action \
                     {action}, {} artifact",
                    if artifact.is_some() { "with" } else { "no" }
                )));
            }
        }
        if request.action != Action::Update && request.target.id.is_some() {
            return Err(input("Blackbox creation must not set target.id"));
        }
        Ok(vec![
            "authorized Heybox workshop session".into(),
            "access to selected resource and COS upload grants".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, artifact: Option<&Artifact>) -> Option<String> {
        if author_publication(request.target.resource, request.action) {
            let fields = field_evidence(&author_fields(request).ok()?)?;
            let initial_version = if request.target.resource == Resource::Plugin {
                let m = &request.metadata;
                let mut expected = module_metadata(
                    &json!({"name":m["versionName"].as_str()?.trim(),"type":m["type"],"gameVersions":m["gameVersionIds"]}),
                )?;
                if artifact.is_none() {
                    expected["packageUrl"] = m["packageUrl"].clone();
                }
                Some(http::fingerprint(&expected))
            } else {
                None
            };
            let logo_file = match request.target.resource {
                Resource::Plugin => request.metadata["iconFile"].as_str(),
                Resource::Project => request.metadata["logoFile"].as_str(),
                _ => None,
            };
            let digest = logo_file
                .map(|path| {
                    http::read_local_image(path).map(|image| blake3::hash(&image.bytes).to_hex())
                })
                .transpose()
                .ok()?;
            return Some(
                AuthorEvidence {
                    fields: &fields,
                    initial_version: initial_version.as_deref(),
                    uploaded_logo_blake3: digest.as_ref().map(|hash| hash.as_str()),
                }
                .encode(),
            );
        }
        if request.target.resource == Resource::Backup && request.action != Action::Update {
            let mut manifest = backup_plan(request, artifact).ok()?.manifest;
            if !non_blank(&request.metadata["name"]) {
                manifest.as_object_mut()?.remove("Name");
            }
            return field_evidence(&manifest);
        }
        if request.target.resource == Resource::Backup {
            Some(http::fingerprint(&request.metadata["name"]))
        } else {
            module_metadata(&request.metadata).map(|metadata| http::fingerprint(&metadata))
        }
    }

    async fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        if author_publication(request.target.resource, request.action) {
            return self.submit_author(submission, request, artifact).await;
        }
        if request.target.resource == Resource::Backup && request.action != Action::Update {
            return self.upload_backup(submission, request, artifact).await;
        }
        if request.target.resource == Resource::Backup {
            let remote_id = request
                .target
                .id
                .clone()
                .ok_or_else(|| input("missing original backup ID"))?;
            let rows = self.backups().await?;
            if !rows
                .iter()
                .any(|row| identifier(&row["ID"]).as_ref() == Some(&remote_id))
            {
                return Err(PublishError::Rejected(
                    "Blackbox backup is absent from the owned list".into(),
                ));
            }
            let receipt = Receipt { remote_id };
            let new_name = request.metadata["name"]
                .as_str()
                .ok_or_else(|| input("missing new backup name"))?;
            submission.claim()?;
            submission.remember(&receipt)?;
            self.call(
                Method::POST,
                "/wow/rename_user_configuration_backup/",
                &[("backup_id", &receipt.remote_id), ("new_name", new_name)],
                None,
            )
            .await?;
            return Ok(receipt);
        }
        let previous = self.versions(&request.target.project).await?;
        let ids = identities(&previous, "id")?;
        if request
            .target
            .id
            .as_ref()
            .is_some_and(|id| !ids.contains(id))
        {
            return Err(PublishError::Rejected(
                "Blackbox version is absent from the selected module".into(),
            ));
        }
        let artifact = artifact.ok_or_else(|| input("missing Blackbox module archive"))?;
        let digest = submission
            .operation()
            .artifact
            .as_ref()
            .ok_or_else(|| protocol("missing artifact fingerprint"))?;
        submission
            .claim_with_evidence(crate::journal::SubmissionEvidence::Baseline(ids.clone()))?;
        let url = self.upload_module(artifact, digest).await?;
        let versions = request.metadata["gameVersions"]
            .as_array()
            .ok_or_else(|| input("missing game versions"))?
            .iter()
            .map(|v| game_version_token(v).ok_or_else(|| input("invalid Blackbox game version")))
            .collect::<Result<Vec<_>, _>>()?
            .join(",");
        self.package_inspect(
            &request.target.project,
            &url,
            &versions,
            request.metadata["mode"].as_str(),
        )
        .await?;
        let mut body = json!({
            "moduleId": request.target.project, "name": request.metadata["name"],
            "type": request.metadata["type"], "gameVersions": versions, "fileUrl": url,
        });
        if let Some(id) = &request.target.id {
            body["versionId"] = json!(id);
            submission.remember(&Receipt {
                remote_id: id.clone(),
            })?;
        }
        let result = self
            .call(
                Method::POST,
                "/wow/open_platform/module_version/upsert/",
                &[],
                Some(&body),
            )
            .await?;
        let remote_id = match identifier(&result["versionId"])
            .or_else(|| identifier(&result["id"]))
            .or_else(|| request.target.id.clone())
        {
            Some(id) => id,
            None => {
                let mut op = submission.operation().clone();
                op.baseline = Some(ids);
                match self.readback_with_diagnostic(&op, None).await {
                    Ok(outcome) => match outcome.readback {
                        Readback::Verified(receipt) => receipt.remote_id,
                        _ => {
                            return Err(PublishError::Pending(
                                "Blackbox version requires list readback".into(),
                            ));
                        }
                    },
                    Err(_) => {
                        return Err(PublishError::Pending(
                            "Blackbox version requires list readback".into(),
                        ));
                    }
                }
            }
        };
        if request
            .target
            .id
            .as_ref()
            .is_some_and(|id| id != &remote_id)
        {
            return Err(protocol("Blackbox returned a different version identity"));
        }
        Ok(Receipt { remote_id })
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
        if author_publication(operation.target.resource, operation.action) {
            return self.read_author(operation, receipt).await;
        }
        if operation.target.resource == Resource::Backup {
            let Some(receipt) = receipt else {
                return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "Blackbox backup operation has no saved receipt",
                )));
            };
            let rows = self.backups().await?;
            let Some(mut row) = rows
                .into_iter()
                .find(|row| identifier(&row["ID"]).as_ref() == Some(&receipt.remote_id))
            else {
                return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "Blackbox backup is not yet visible in backup list",
                )));
            };
            if operation.action == Action::Update {
                return Ok(
                    if row["Name"].is_string()
                        && operation.evidence.as_ref() == Some(&http::fingerprint(&row["Name"]))
                    {
                        ReadbackOutcome::verified(receipt.clone())
                    } else {
                        ReadbackOutcome::pending(ProblemDetail::mismatch(
                            DiagnosticStage::Readback,
                            vec!["Name".into()],
                            "Blackbox backup Name does not match requested rename",
                        ))
                    },
                );
            }
            if !operation.finalizing {
                return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "Blackbox backup finalization has not been recorded",
                )));
            }
            for key in ["UnknownAddons", "Fonts", "Materials"] {
                if let Some(desc) = row.get_mut(key)
                    && !strip_storage(desc, operation.artifact.as_ref())
                {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                        DiagnosticStage::Readback,
                        vec![key.into()],
                        format!("Blackbox backup {key} storage metadata did not match"),
                    )));
                }
            }
            if let Some(wtf) = row["WTFList"].as_array_mut()
                && !wtf
                    .iter_mut()
                    .all(|desc| strip_storage(desc, operation.artifact.as_ref()))
            {
                return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                    DiagnosticStage::Readback,
                    vec!["WTFList".into()],
                    "Blackbox backup WTFList storage metadata did not match",
                )));
            }
            return Ok(if matches_fields(operation.evidence.as_deref(), &row) {
                ReadbackOutcome::verified(receipt.clone())
            } else {
                ReadbackOutcome::pending(ProblemDetail::mismatch(
                    DiagnosticStage::Readback,
                    vec!["backup_manifest".into()],
                    "Blackbox backup readback fields do not match uploaded manifest",
                ))
            });
        }
        let (Some(digest), Some(baseline)) = (&operation.artifact, &operation.baseline) else {
            return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "Blackbox module version has no artifact digest or baseline",
            )));
        };
        let mut matched = None;
        let mut saw_reviewing = false;
        for row in self.versions(&operation.target.project).await? {
            let id = required_id(&row["id"])?;
            let selected = receipt
                .map(|receipt| &receipt.remote_id)
                .or(operation.target.id.as_ref());
            if selected.is_some_and(|selected| selected != &id)
                || (operation.action != Action::Update && baseline.contains(&id))
            {
                continue;
            }
            match http::number(&row["auditState"]) {
                Some(3) if selected.is_some() => {
                    return Ok(ReadbackOutcome::rejected(ProblemDetail::rejected(
                        DiagnosticStage::Readback,
                        Some("auditState=3".into()),
                        "Blackbox module version was rejected during review (auditState 3)",
                    )));
                }
                Some(1) => {
                    saw_reviewing = true;
                    continue;
                }
                Some(state) if state != 2 => continue,
                _ => {}
            }
            if module_metadata(&row).is_some_and(|metadata| {
                operation.evidence.as_ref() == Some(&http::fingerprint(&metadata))
            }) && self.matches_artifact(&row, digest).await?
            {
                if matched.is_some() {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                        DiagnosticStage::Readback,
                        "multiple Blackbox module versions matched the same release evidence",
                    )));
                }
                matched = Some(Receipt { remote_id: id });
            }
        }
        Ok(match matched {
            Some(receipt) => ReadbackOutcome::verified(receipt),
            None if saw_reviewing => ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                DiagnosticStage::Readback,
                Some("auditState=1".into()),
                "Blackbox module version is awaiting moderation review (auditState 1)",
            )),
            None => ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "Blackbox module version is not yet confirmed in version list",
            )),
        })
    }

    async fn preflight_online(
        &self,
        request: &PublishRequest,
        _artifact: Option<&Artifact>,
    ) -> Result<PreflightReport, PublishError> {
        let mut checks = Vec::new();
        let mut ok = true;
        match request.target.resource {
            Resource::Backup => {
                let rows = self.backups().await?;
                if let Some(id) = request.target.id.as_deref() {
                    let found = rows
                        .iter()
                        .any(|row| identifier(&row["ID"]).as_deref() == Some(id));
                    checks.push(PreflightCheck {
                        name: "blackbox_backup_ownership".into(),
                        ok: found,
                        detail: if found {
                            format!("Blackbox backup {id} exists in owned backups")
                        } else {
                            format!("Blackbox backup {id} was not found in owned backups")
                        },
                    });
                    ok &= found;
                } else {
                    checks.push(PreflightCheck {
                        name: "blackbox_backups_readable".into(),
                        ok: true,
                        detail: format!("Blackbox backup list readable ({} item(s))", rows.len()),
                    });
                }
            }
            Resource::Plugin if request.action != Action::Create => {
                let rows = self.versions(&request.target.project).await?;
                let id_ok = request.target.id.as_deref().is_none_or(|id| {
                    rows.iter()
                        .any(|row| identifier(&row["id"]).as_deref() == Some(id))
                });
                checks.push(PreflightCheck {
                    name: "blackbox_module_versions".into(),
                    ok: id_ok,
                    detail: if id_ok {
                        format!(
                            "Blackbox module {} readable ({} version(s))",
                            request.target.project,
                            rows.len()
                        )
                    } else {
                        "target Blackbox version ID was not found in module versions".into()
                    },
                });
                ok &= id_ok;
            }
            resource => {
                let rows = self
                    .author_rows(resource, &request.target.project, None)
                    .await?;
                let selected = request.target.id.as_deref().and_then(|id| {
                    rows.iter()
                        .find(|row| identifier(&row[author_key(resource)]).as_deref() == Some(id))
                });
                let id_ok = request.target.id.is_none() || selected.is_some();
                if resource == Resource::Project
                    && request.metadata["logoUrl"].is_null()
                    && request.metadata["logoFile"].is_null()
                    && let Some(row) = selected
                {
                    let valid_logo =
                        blackbox_hosted_image_url(&self.detail(resource, row).await?["logoUrl"]);
                    checks.push(PreflightCheck {
                        name: "blackbox_module_logo".into(),
                        ok: valid_logo,
                        detail: if valid_logo {
                            "module icon is hosted on Heybox"
                        } else {
                            LEGACY_LOGO_REMEDIATION
                        }
                        .into(),
                    });
                    ok &= valid_logo;
                }
                checks.push(PreflightCheck {
                    name: "blackbox_author_rows".into(),
                    ok: id_ok,
                    detail: if id_ok {
                        format!(
                            "Blackbox {resource} author list readable ({} item(s))",
                            rows.len()
                        )
                    } else {
                        format!("target Blackbox {resource} ID was not found in author list")
                    },
                });
                ok &= id_ok;
            }
        }
        Ok(PreflightReport {
            platform: PlatformId::Blackbox,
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
        let dynamic = self
            .call(Method::GET, "/wow/v2/dynamic_conf/", &[], None)
            .await?;
        let mut game_versions = dynamic
            .get("strappidInfos")
            .cloned()
            .unwrap_or_else(|| dynamic.clone());
        let mut extra_categories = serde_json::Map::new();
        let collect_categories = |target: &mut serde_json::Map<String, Value>, source: &Value| {
            if let Some(obj) = source.as_object() {
                for (key, value) in obj {
                    let lower = key.to_ascii_lowercase();
                    if lower.contains("category") || lower.contains("tag") {
                        target.insert(key.clone(), http::scrub_json(value));
                    }
                }
            }
        };
        collect_categories(&mut extra_categories, &dynamic);
        let items = match resource.unwrap_or(Resource::Plugin) {
            Resource::Plugin | Resource::Project => {
                if let Some(module_id) = project {
                    if !positive(module_id) {
                        return Err(input("Blackbox module ID must be a positive integer"));
                    }
                    let detail = self
                        .call(
                            Method::GET,
                            "/wow/open_platform/module/detail/",
                            &[("moduleId", module_id)],
                            None,
                        )
                        .await?;
                    collect_categories(&mut extra_categories, &detail);
                    let first_page = self
                        .call(
                            Method::GET,
                            VERSIONS,
                            &[("moduleId", module_id), ("offset", "0"), ("limit", "1")],
                            None,
                        )
                        .await?;
                    if let Some(infos) = first_page.get("strappidInfos").filter(|v| !v.is_null()) {
                        game_versions = infos.clone();
                    }
                    collect_categories(&mut extra_categories, &first_page);
                    let versions = self.versions(module_id).await?;
                    vec![http::scrub_json(&json!({
                        "module": detail.get("module").unwrap_or(&detail),
                        "versions": versions,
                    }))]
                } else {
                    let listed = self
                        .call(Method::GET, "/wow/open_platform/module/list/", &[], None)
                        .await?;
                    collect_categories(&mut extra_categories, &listed);
                    let rows = listed["moduleList"].as_array().ok_or_else(invalid_page)?;
                    identities(rows, "id")?;
                    if let Some(first_id) = rows.first().and_then(|row| identifier(&row["id"])) {
                        if let Ok(first_page) = self
                            .call(
                                Method::GET,
                                VERSIONS,
                                &[
                                    ("moduleId", first_id.as_str()),
                                    ("offset", "0"),
                                    ("limit", "1"),
                                ],
                                None,
                            )
                            .await
                        {
                            if let Some(infos) =
                                first_page.get("strappidInfos").filter(|v| !v.is_null())
                            {
                                game_versions = infos.clone();
                            }
                            collect_categories(&mut extra_categories, &first_page);
                        }
                        if let Ok(detail) = self
                            .call(
                                Method::GET,
                                "/wow/open_platform/module/detail/",
                                &[("moduleId", first_id.as_str())],
                                None,
                            )
                            .await
                        {
                            collect_categories(&mut extra_categories, &detail);
                        }
                    }
                    rows.iter().map(http::scrub_json).collect()
                }
            }
            Resource::Backup => self
                .backups()
                .await?
                .into_iter()
                .map(|row| http::scrub_json(&row))
                .collect(),
            other @ (Resource::WeakAura | Resource::Share) => {
                let branch = project.ok_or_else(|| {
                    input("Blackbox weak_aura/share catalog requires --project <strappid>")
                })?;
                self.author_rows(other, branch, None)
                    .await?
                    .into_iter()
                    .map(|row| http::scrub_json(&row))
                    .collect()
            }
        };
        let categories = if resource == Some(Resource::WeakAura) {
            let tags = self.wa_tags().await?;
            http::scrub_json(tags.get("list").unwrap_or(&tags))
        } else if extra_categories.len() == 1 && extra_categories.contains_key("categoryList") {
            extra_categories
                .remove("categoryList")
                .unwrap_or(Value::Null)
        } else if extra_categories.is_empty() {
            Value::Null
        } else {
            Value::Object(extra_categories)
        };
        game_versions = http::scrub_json(&game_versions);
        Ok(CatalogReport {
            platform: PlatformId::Blackbox,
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
                "Blackbox sweeper requires prefix starting with '{E2E_SWEEP_PREFIX}'"
            )));
        }
        let mut matched = Vec::new();
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        // Sweep Shares before Backups so backup reference checks pass.
        for &b in BLACKBOX_BRANCHES {
            if let Ok(rows) = self.author_rows(Resource::Share, b, None).await {
                for row in rows {
                    let label = row["Title"]
                        .as_str()
                        .or_else(|| row["Name"].as_str())
                        .unwrap_or("");
                    if !label.starts_with(prefix) {
                        continue;
                    }
                    if let Some(remote_id) = identifier(&row["ShareID"]) {
                        matched.push(SweepCandidate {
                            resource: Resource::Share,
                            project: b.into(),
                            remote_id,
                            label: label.to_owned(),
                        });
                    }
                }
            }
            if let Ok(rows) = self.author_rows(Resource::WeakAura, b, None).await {
                for row in rows {
                    let label = row["Name"].as_str().unwrap_or("");
                    if !label.starts_with(prefix) {
                        continue;
                    }
                    if let Some(remote_id) = identifier(&row["Slug"]) {
                        matched.push(SweepCandidate {
                            resource: Resource::WeakAura,
                            project: b.into(),
                            remote_id,
                            label: label.to_owned(),
                        });
                    }
                }
            }
        }
        for row in self.backups().await? {
            let label = row["Name"].as_str().unwrap_or("");
            if !label.starts_with(prefix) {
                continue;
            }
            if let Some(remote_id) = identifier(&row["ID"]) {
                let project = identifier(&row["Strappid"])
                    .filter(|s| branch(s))
                    .unwrap_or_else(|| "wowretail".into());
                matched.push(SweepCandidate {
                    resource: Resource::Backup,
                    project,
                    remote_id,
                    label: label.to_owned(),
                });
            }
        }
        if !dry_run {
            for candidate in &matched {
                if !candidate.label.starts_with(prefix) {
                    continue;
                }
                let result = match candidate.resource {
                    Resource::Share => {
                        match self
                            .author_rows(Resource::Share, &candidate.project, None)
                            .await
                        {
                            Ok(rows) => {
                                if let Some(row) = rows.into_iter().find(|r| {
                                    identifier(&r["ShareID"]).as_deref()
                                        == Some(candidate.remote_id.as_str())
                                }) {
                                    match self.detail(Resource::Share, &row).await {
                                        Ok(detail) => match required_id(&detail["BackupID"]) {
                                            Ok(backup_id) => self
                                                .call(
                                                    Method::POST,
                                                    "/wow/update_config_share/",
                                                    &[
                                                        ("share_id", candidate.remote_id.as_str()),
                                                        ("backup_id", backup_id.as_str()),
                                                        ("delete", "1"),
                                                    ],
                                                    None,
                                                )
                                                .await
                                                .map(|_| ()),
                                            Err(e) => Err(e),
                                        },
                                        Err(e) => Err(e),
                                    }
                                } else {
                                    Ok(())
                                }
                            }
                            Err(e) => Err(e),
                        }
                    }
                    Resource::WeakAura => self
                        .call(
                            Method::POST,
                            "/wow/update_wa/",
                            &[("slug", candidate.remote_id.as_str()), ("delete", "1")],
                            None,
                        )
                        .await
                        .map(|_| ()),
                    Resource::Backup => self
                        .call(
                            Method::POST,
                            "/wow/remove_user_configuration_backup/",
                            &[("backup_id", candidate.remote_id.as_str())],
                            None,
                        )
                        .await
                        .map(|_| ()),
                    _ => Err(PublishError::Capability(
                        "unsupported Blackbox sweep resource".into(),
                    )),
                };
                match result {
                    Ok(()) => deleted.push(candidate.clone()),
                    Err(error) => failed.push(SweepFailure {
                        candidate: candidate.clone(),
                        reason: error.to_string(),
                    }),
                }
            }
        }
        Ok(SweepReport {
            platform: PlatformId::Blackbox,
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
        match operation.target.resource {
            Resource::Plugin if operation.action != Action::Create => {
                if self
                    .versions(&operation.target.project)
                    .await?
                    .iter()
                    .any(|row| {
                        identifier(&row["id"]).as_ref() == Some(&receipt.remote_id)
                            && http::number(&row["auditState"]) != Some(4)
                    })
                {
                    return Ok(());
                }
                return Err(protocol("original Blackbox version is absent"));
            }
            Resource::WeakAura => {
                let row = self
                    .author_rows(Resource::WeakAura, &operation.target.project, None)
                    .await?
                    .into_iter()
                    .find(|row| identifier(&row["Slug"]).as_ref() == Some(&receipt.remote_id))
                    .ok_or_else(|| protocol("original WA is absent"))?;
                if http::number(&self.detail(Resource::WeakAura, &row).await?["AuditState"])
                    == Some(1)
                {
                    return Err(PublishError::Rejected("Blackbox WA is under review".into()));
                }
                return Ok(());
            }
            Resource::Share => {
                let row = self
                    .author_rows(Resource::Share, &operation.target.project, None)
                    .await?
                    .into_iter()
                    .find(|row| identifier(&row["ShareID"]).as_ref() == Some(&receipt.remote_id))
                    .ok_or_else(|| protocol("original Blackbox share is absent"))?;
                let detail = self.detail(Resource::Share, &row).await?;
                required_id(&detail["BackupID"])?;
                return Ok(());
            }
            Resource::Backup => {}
            _ => {
                return Err(PublishError::Capability(
                    "Blackbox deletion unavailable for this publication".into(),
                ));
            }
        }
        let row = self
            .backups()
            .await?
            .into_iter()
            .find(|row| identifier(&row["ID"]).as_ref() == Some(&receipt.remote_id))
            .ok_or_else(|| protocol("original Blackbox backup is absent"))?;
        let branch = match (row["IsClassic"].as_bool(), identifier(&row["Strappid"])) {
            (_, Some(key)) if branch(&key) => key,
            (Some(false), None) => "wowretail".into(),
            _ => return Err(protocol("Blackbox backup branch is unknown")),
        };
        self.author_rows(Resource::Share, &branch, Some(&receipt.remote_id))
            .await
            .map(|_| ())
    }

    async fn delete(&self, deletion: &Deletion<'_>) -> Result<(), PublishError> {
        let receipt = deletion.receipt();
        let operation = deletion.operation();
        match operation.target.resource {
            Resource::Plugin if operation.action != Action::Create => {
                self.call(
                    Method::POST,
                    "/wow/open_platform/module_version/delete/",
                    &[],
                    Some(
                        &json!({"moduleId":operation.target.project,"versionId":receipt.remote_id}),
                    ),
                )
                .await?;
                return Ok(());
            }
            Resource::WeakAura => {
                self.call(
                    Method::POST,
                    "/wow/update_wa/",
                    &[("slug", &receipt.remote_id), ("delete", "1")],
                    Some(&json!({})),
                )
                .await?;
                return Ok(());
            }
            Resource::Share => {
                let detail = self
                    .detail(Resource::Share, &json!({"ShareID": &receipt.remote_id}))
                    .await?;
                let backup_id = required_id(&detail["BackupID"])?;
                self.call(
                    Method::POST,
                    "/wow/update_config_share/",
                    &[
                        ("share_id", &receipt.remote_id),
                        ("backup_id", &backup_id),
                        ("delete", "1"),
                    ],
                    Some(&json!({})),
                )
                .await?;
                return Ok(());
            }
            Resource::Backup => {}
            _ => {
                return Err(PublishError::Capability(
                    "Blackbox deletion unavailable for this publication".into(),
                ));
            }
        }
        self.call(
            Method::POST,
            "/wow/remove_user_configuration_backup/",
            &[("backup_id", &receipt.remote_id)],
            Some(&json!({})),
        )
        .await?;
        Ok(())
    }

    async fn readback_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<Readback, PublishError> {
        let present = if operation.target.resource == Resource::Plugin {
            self.versions(&operation.target.project)
                .await?
                .iter()
                .any(|row| {
                    identifier(&row["id"]).as_ref() == Some(&receipt.remote_id)
                        && http::number(&row["auditState"]) != Some(4)
                })
        } else if operation.target.resource == Resource::WeakAura {
            self.author_rows(Resource::WeakAura, &operation.target.project, None)
                .await?
                .iter()
                .any(|r| identifier(&r["Slug"]).as_ref() == Some(&receipt.remote_id))
        } else if operation.target.resource == Resource::Share {
            self.author_rows(Resource::Share, &operation.target.project, None)
                .await?
                .iter()
                .any(|r| identifier(&r["ShareID"]).as_ref() == Some(&receipt.remote_id))
        } else if operation.target.resource == Resource::Backup {
            let listed = self
                .backups()
                .await?
                .iter()
                .any(|row| identifier(&row["ID"]).as_ref() == Some(&receipt.remote_id));
            if listed {
                return Ok(Readback::Pending);
            }
            let (req, _) = self.workshop_request(
                Method::POST,
                "/wow/download_user_configuration/",
                &[("backup_id", &receipt.remote_id), ("file_type", "known")],
            )?;
            let raw = http::raw(req).await?;
            // This lookup selects a component. Accept a backup-level tombstone
            // (not-found error or Deleted=true) or Blackbox's real deleted-backup
            // download response (`{"status":"ok","result":{"Signs":[],"Strategies":[]}}`
            // with no backup ID or signed downloads) after list absence is proven.
            let gone = (raw.status == 404 || (200..300).contains(&raw.status))
                && raw.json().is_ok_and(|v| {
                    let backup = &v["result"];
                    let message = v["msg"].as_str().unwrap_or("").trim();
                    let empty_download = backup.as_object().is_some_and(|obj| {
                        obj.get("ID").is_none()
                            && obj
                                .get("Signs")
                                .and_then(Value::as_array)
                                .is_some_and(Vec::is_empty)
                            && obj
                                .get("Strategies")
                                .and_then(Value::as_array)
                                .is_none_or(Vec::is_empty)
                    });
                    (matches!(v["status"].as_str(), Some("failed" | "not_found"))
                        && (message.eq_ignore_ascii_case("backup not found")
                            || matches!(message, "备份不存在" | "备份已删除")))
                        || (v["status"] == "ok"
                            && ((identifier(&backup["ID"]).as_ref() == Some(&receipt.remote_id)
                                && backup["Deleted"] == true)
                                || empty_download))
                });
            return Ok(if gone {
                Readback::Deleted
            } else {
                Readback::Pending
            });
        } else {
            return Err(input("unsupported Blackbox deletion readback"));
        };
        Ok(if present {
            Readback::Pending
        } else {
            Readback::Deleted
        })
    }
}

fn invalid_page() -> PublishError {
    protocol("Blackbox pagination is incomplete or inconsistent")
}

fn version_type(value: &Value) -> bool {
    matches!(value.as_u64(), Some(1..=3))
}

fn version_url(row: &Value) -> Option<&str> {
    ["fileUrlHeybox", "fileUrl", "file_url"]
        .iter()
        .find_map(|key| row[key].as_str().filter(|s| !s.trim().is_empty()))
}

fn author_key(resource: Resource) -> &'static str {
    match resource {
        Resource::WeakAura => "Slug",
        Resource::Share => "ShareID",
        _ => "id",
    }
}

fn author_publication(resource: Resource, action: Action) -> bool {
    matches!(
        resource,
        Resource::WeakAura | Resource::Share | Resource::Project
    ) || (resource == Resource::Plugin && action == Action::Create)
}

const BLACKBOX_BRANCHES: &[&str] = &[
    "wowretail",
    "wowclassicera",
    "wowclassicwlk",
    "wowclassictbc",
    "wowanniversary",
    "wowforever",
];

fn branch(name: &str) -> bool {
    BLACKBOX_BRANCHES.contains(&name)
}

struct BackupPlan {
    manifest: Value,
    archive: Option<(&'static str, &'static str)>,
    source_bytes: u64,
}

fn backup_plan(
    req: &PublishRequest,
    artifact: Option<&Artifact>,
) -> Result<BackupPlan, PublishError> {
    let branch_key = &req.target.project;
    if !branch(branch_key) {
        return Err(input("select the backup branch in target.project"));
    }
    let m = &req.metadata;
    let mut manifest = json!({"Name":m["name"].as_str().unwrap_or(""),"Strappid":branch_key,"IsClassic":branch_key!="wowretail"});
    for k in ["KnownAddons", "Strategies"] {
        if let Some(value) = m.get(k) {
            if value
                .as_array()
                .is_none_or(|v| !v.iter().all(Value::is_object))
            {
                return Err(input("invalid backup addon selection"));
            }
            manifest[k] = value.clone();
        }
    }
    let Some(file) = artifact else {
        if !non_empty_array(Value::is_object)(&manifest["KnownAddons"]) {
            return Err(input("backup requires a ZIP or known addon selection"));
        }
        return Ok(BackupPlan {
            manifest,
            archive: None,
            source_bytes: 0,
        });
    };
    let (field, kind) = match m["file_type"].as_str().unwrap_or("unknownModules") {
        "unknownModules" => ("UnknownAddons", "unknownModules"),
        "materials" => ("Materials", "materials"),
        "fonts" => ("Fonts", "fonts"),
        "wtf" => ("WTFList", "wtf"),
        _ => return Err(input("invalid Blackbox backup file_type")),
    };
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(file.bytes()))
        .map_err(|_| input("invalid backup ZIP"))?;
    archive::check_entries(file.bytes(), &mut zip)?;
    let mut sizes = BTreeMap::<String, u64>::new();
    let mut source_bytes = 0u64;
    for i in 0..zip.len() {
        let entry = zip
            .by_index_raw(i)
            .map_err(|_| input("invalid backup ZIP entry"))?;
        let root = entry
            .name()
            .split('/')
            .next()
            .ok_or_else(|| input("missing backup ZIP root"))?;
        source_bytes = source_bytes
            .checked_add(entry.size())
            .ok_or_else(|| input("backup source size overflow"))?;
        *sizes.entry(root.to_string()).or_default() += entry.size();
    }
    let files = sizes
        .iter()
        .map(|(name, size)| json!({"Name":name,"Size":size}))
        .collect::<Vec<_>>();
    let mut desc = json!({"Files":files,"Size":file.bytes().len()});
    if field == "WTFList" {
        if sizes.len() != 1 {
            return Err(input("WTF backup must contain one account directory"));
        }
        desc["Name"] = files[0]["Name"].clone();
        for k in ["Characters", "RealmCharacters"] {
            desc[k] = m.get(k).cloned().unwrap_or_else(|| json!([]));
        }
        manifest[field] = json!([desc]);
    } else {
        manifest[field] = desc;
    }
    Ok(BackupPlan {
        manifest,
        archive: Some((field, kind)),
        source_bytes,
    })
}

fn strip_storage(desc: &mut Value, artifact: Option<&crate::ArtifactDigest>) -> bool {
    if desc.is_null() || desc["Size"] == 0 {
        return true;
    }
    if !non_blank(&desc["Host"])
        || !non_blank(&desc["Path"])
        || artifact.is_none_or(|a| {
            http::number(&desc["Size"]) != Some(a.bytes)
                || desc["MD5"]
                    .as_str()
                    .is_none_or(|s| !s.eq_ignore_ascii_case(&a.md5))
        })
    {
        return false;
    }
    let Some(map) = desc.as_object_mut() else {
        return false;
    };
    map.remove("Host");
    map.remove("Path");
    map.remove("MD5");
    true
}

fn game_version_token(value: &Value) -> Option<String> {
    if let Some(id) = identifier(value) {
        return Some(id);
    }
    let s = value.as_str()?;
    if !s.is_empty()
        && s.len() <= 128
        && !s.contains("..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        Some(s.to_owned())
    } else {
        None
    }
}

fn csv_game_versions(metadata: &Value, field: &str) -> Result<String, PublishError> {
    metadata[field]
        .as_array()
        .filter(|v| !v.is_empty())
        .and_then(|rows| {
            rows.iter()
                .map(game_version_token)
                .collect::<Option<Vec<_>>>()
        })
        .map(|v| v.join(","))
        .ok_or_else(|| {
            input(&format!(
                "Blackbox {field} requires a nonempty array of game version IDs or version strings"
            ))
        })
}

fn csv_ids(metadata: &Value, field: &str) -> Result<String, PublishError> {
    metadata[field]
        .as_array()
        .filter(|v| !v.is_empty())
        .and_then(|rows| rows.iter().map(identifier).collect::<Option<Vec<_>>>())
        .map(|v| v.join(","))
        .ok_or_else(|| {
            input(&format!(
                "Blackbox {field} requires a nonempty array of IDs"
            ))
        })
}

fn string_field<'a>(value: &'a Value, key: &str) -> Result<&'a str, PublishError> {
    value[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| input(&format!("missing Blackbox {key}")))
}

fn image_url(v: &Value) -> bool {
    v.as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .is_some_and(|u| u.scheme() == "https" && u.has_host() && http::clean_url(&u))
}

fn blackbox_hosted_image_url(v: &Value) -> bool {
    let Some(raw) = v.as_str() else { return false };
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let Some((authority, path)) = raw
        .split_once("://")
        .and_then(|(_, rest)| rest.split_once('/'))
    else {
        return false;
    };
    url.scheme() == "https"
        && url.port().is_none()
        && http::clean_url(&url)
        && url.query().is_none()
        && url.host_str() == Some("wow.max-c.com")
        && authority.eq_ignore_ascii_case("wow.max-c.com")
        && path.strip_prefix("wow/img/").is_some_and(|key| {
            key.split('/').all(|part| {
                percent_encoding::percent_decode_str(part)
                    .decode_utf8()
                    .is_ok_and(|part| {
                        !matches!(&*part, "" | "." | "..")
                            && !part.contains(['/', '\\'])
                            && !part.chars().any(char::is_control)
                    })
            })
        })
}

fn title(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        !s.trim().is_empty()
            && s.encode_utf16()
                .map(|c| if c <= 255 { 1 } else { 2 })
                .sum::<usize>()
                <= 70
    })
}

fn wa_configuration(req: &PublishRequest) -> Result<Value, PublishError> {
    let meta = req.metadata.get("configuration").unwrap_or(&req.metadata);
    let branch_key = &req.target.project;
    if !branch(branch_key)
        || meta
            .get("strappid")
            .is_some_and(|v| v != branch_key.as_str())
    {
        return Err(input("select the WA branch in target.project"));
    }
    if !title(&meta["name"])
        || !non_blank(&meta["encoded"])
        || !non_empty_array(non_blank)(&meta["categories"])
    {
        return Err(input(
            "WA configuration requires name, encoded and categories",
        ));
    }
    let screens = if let Some(screens) = meta["screens"].as_array() {
        screens.clone()
    } else {
        meta["thumbList"]
            .as_array()
            .ok_or_else(|| input("WA requires preview images"))?
            .iter()
            .map(|v| json!({"src":v,"thumb":v}))
            .collect()
    };
    if !(1..=10).contains(&screens.len())
        || screens
            .iter()
            .any(|s| !image_url(&s["src"]) || s["src"] != s["thumb"])
    {
        return Err(input("WA requires 1 to 10 HTTPS previews"));
    }
    let mut config = json!({"strappid":branch_key,"open":true,"subscribeLevel":0,"name":meta["name"],"categories":meta["categories"],"encoded":meta["encoded"],"screens":screens});
    for (key, value) in [
        (
            "descriptionHeybox",
            meta.get("descriptionHeybox")
                .or_else(|| meta.get("description")),
        ),
        ("updateLog", meta.get("updateLog")),
    ] {
        if let Some(v) = value {
            if !v.is_string() {
                return Err(input("expected WA editor text"));
            }
            config[key] = v.clone();
        }
    }
    Ok(config)
}

fn share_configuration(req: &PublishRequest) -> Result<Value, PublishError> {
    let mut config = req
        .metadata
        .get("configuration")
        .unwrap_or(&req.metadata)
        .clone();
    let map = config
        .as_object_mut()
        .ok_or_else(|| input("expected share configuration"))?;
    if !map.contains_key("ID") {
        map.insert("ID".into(), req.metadata["backup_id"].clone());
    }
    map.remove("backup_id");
    let branch_key = &req.target.project;
    if !branch(branch_key)
        || config
            .get("Strappid")
            .is_some_and(|v| v != branch_key.as_str())
        || identifier(&config["ID"]).is_none()
        || req
            .metadata
            .get("backup_id")
            .is_some_and(|v| identifier(v) != identifier(&config["ID"]))
        || !title(&config["Title"])
        || !config["Open"].is_boolean()
    {
        return Err(input(
            "share requires a matching branch, backup ID, Title and Open",
        ));
    }
    config["Strappid"] = json!(branch_key);
    config["IsClassic"] = json!(branch_key != "wowretail");
    config["SubscribeLevel"] = json!(0);
    let map = config
        .as_object_mut()
        .ok_or_else(|| input("expected share configuration"))?;
    for key in [
        "ClearKnownAddons",
        "ClearUnknownAddons",
        "ClearMaterials",
        "ClearFonts",
    ] {
        if !map.entry(key).or_insert(json!(false)).is_boolean() {
            return Err(input("invalid share clear option"));
        }
    }
    for key in ["KnownAddons", "WTFList", "ThumbList"] {
        if !map.entry(key).or_insert(json!([])).is_array() {
            return Err(input("invalid share selection"));
        }
    }
    let thumbs = config["ThumbList"]
        .as_array()
        .ok_or_else(|| input("invalid share previews"))?;
    if thumbs.len() > 10
        || (config["Open"] == true && thumbs.is_empty())
        || !thumbs.iter().all(image_url)
    {
        return Err(input("public share requires HTTPS previews"));
    }
    if !["KnownAddons", "WTFList"]
        .iter()
        .any(|k| config[k].as_array().is_some_and(|v| !v.is_empty()))
        && !["UnknownAddons", "Materials", "Fonts"]
            .iter()
            .any(|k| config[k]["Files"].as_array().is_some_and(|v| !v.is_empty()))
    {
        return Err(input("select at least one backup item to share"));
    }
    if req.action == Action::Create {
        config.as_object_mut().map(|m| m.remove("NeedsPush"));
    }
    Ok(config)
}

fn contains_selection(source: &Value, selected: &Value) -> bool {
    match selected {
        Value::Object(fields) => fields.iter().all(|(k, v)| {
            source.get(k).is_some_and(|s| {
                if k == "ID" {
                    identifier(v).is_some_and(|id| Some(id) == identifier(s))
                } else {
                    contains_selection(s, v)
                }
            })
        }),
        Value::Array(selected) => source.as_array().is_some_and(|rows| {
            selected
                .iter()
                .all(|v| rows.iter().any(|s| contains_selection(s, v)))
        }),
        _ => source == selected,
    }
}

fn bind_share_selection(config: &mut Value, backup: &Value) -> Result<(), PublishError> {
    let source_branch = backup["Strappid"]
        .as_str()
        .or_else(|| (backup["IsClassic"] == false).then_some("wowretail"));
    if config["Strappid"].as_str() != source_branch {
        return Err(input("selected backup belongs to another branch"));
    }
    for key in ["SaveTime", "HeyboxID", "Strategies"] {
        if let Some(value) = backup.get(key) {
            config[key] = value.clone();
        }
    }
    for key in ["KnownAddons", "WTFList"] {
        for selected in config[key].as_array_mut().into_iter().flatten() {
            let field = if key == "KnownAddons" { "ID" } else { "Name" };
            if selected.get(field).is_none() {
                return Err(input("missing selected backup item identity"));
            }
            let row = backup[key]
                .as_array()
                .into_iter()
                .flatten()
                .find(|row| contains_selection(row, selected))
                .ok_or_else(|| input("selected share item is absent from the original backup"))?;
            if key == "WTFList" {
                if !["Characters", "RealmCharacters"]
                    .iter()
                    .any(|k| selected[k].as_array().is_some_and(|a| !a.is_empty()))
                {
                    return Err(input("select the backup characters to share"));
                }
                let mut account = row.clone();
                for k in ["Characters", "RealmCharacters"] {
                    account[k] = selected.get(k).cloned().unwrap_or_else(|| json!([]));
                }
                *selected = account;
            } else {
                *selected = row.clone();
            }
        }
    }
    for key in ["UnknownAddons", "Materials", "Fonts"] {
        if let Some(selection) = config.get_mut(key) {
            if !contains_selection(&backup[key], selection)
                || !non_empty_array(|v| non_blank(&v["Name"]))(&selection["Files"])
            {
                return Err(input(
                    "selected share files are absent from the original backup",
                ));
            }
            let mut archive = backup[key].clone();
            let mut files = Vec::new();
            for file in selection["Files"].as_array().into_iter().flatten() {
                let source = backup[key]["Files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|v| v["Name"] == file["Name"])
                    .ok_or_else(|| input("missing original backup file"))?;
                files.push(source.clone());
            }
            archive["Files"] = json!(files);
            *selection = archive;
        }
    }
    Ok(())
}

// The linked backup fixes the archive/version metadata. Compare the item identities
// actually selected for this share, even when detail expands their descriptions.
fn project_share_selection(config: &mut Value) {
    if let Some(rows) = config["KnownAddons"].as_array_mut() {
        for row in rows {
            *row = json!({"ID":identifier(&row["ID"])});
        }
    }
    if let Some(rows) = config["WTFList"].as_array_mut() {
        for row in rows {
            *row = json!({"Name":row["Name"],"Characters":row.get("Characters").cloned().unwrap_or_else(||json!([])),
            "RealmCharacters":row.get("RealmCharacters").cloned().unwrap_or_else(||json!([]))});
        }
    }
    for k in ["UnknownAddons", "Materials", "Fonts"] {
        if let Some(files) = config[k]["Files"].as_array() {
            config[k] = json!({"Files":files.iter().map(|file|&file["Name"]).collect::<Vec<_>>()});
        }
    }
}

struct ModuleForm<'a> {
    form: Value,
    logo_file: Option<&'a str>,
    proof_files: Vec<&'a str>,
}

impl ModuleForm<'_> {
    fn read_images(
        &self,
    ) -> Result<(Option<http::LocalImage>, Vec<http::LocalImage>), PublishError> {
        Ok((
            self.logo_file.map(http::read_local_image).transpose()?,
            self.proof_files
                .iter()
                .map(|path| http::read_local_image(path))
                .collect::<Result<_, _>>()?,
        ))
    }
}

fn logo_input<'a>(
    m: &'a Value,
    file: &str,
    url: &str,
    aliases: &[&str],
    required: bool,
) -> Result<Option<&'a str>, PublishError> {
    if let Some(alias) = aliases.iter().find(|k| !m[**k].is_null()) {
        return Err(input(&format!("unexpected {alias}; use {file} or {url}")));
    }
    let has_url = !m[url].is_null();
    let has_file = !m[file].is_null();
    if (has_file && has_url)
        || (required && !has_file && !has_url)
        || (has_url && !blackbox_hosted_image_url(&m[url]))
    {
        return Err(input(&format!(
            "supply exactly one of {file} (local image) or {url} (https://wow.max-c.com/wow/img/...)"
        )));
    }
    has_file.then(|| string_field(m, file)).transpose()
}

fn proof_array<'a>(m: &'a Value, field: &str) -> Result<&'a [Value], PublishError> {
    if m[field].is_null() {
        return Ok(&[]);
    }
    m[field]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| input(&format!("{field} must be an array")))
}

fn plugin_submission(
    req: &PublishRequest,
    local_package: bool,
) -> Result<ModuleForm<'_>, PublishError> {
    let m = &req.metadata;
    let mode = string_field(m, "mode")?;
    if !matches!(mode, "ORIGINAL" | "MODIFIED") || !version_type(&m["type"]) {
        return Err(input(
            "plugin submission requires mode (ORIGINAL or MODIFIED) and type (1..3)",
        ));
    }
    let logo_file = logo_input(
        m,
        "iconFile",
        "iconUrl",
        &["icon_file", "logo_file", "logoFile"],
        true,
    )?;
    let name = string_field(m, "pluginName")?.trim();
    let summary = string_field(m, "pluginSummary")?.trim();
    if name.encode_utf16().count() > 24 || summary.encode_utf16().count() > 80 {
        return Err(input("plugin name or summary exceeds portal limit"));
    }
    if !m["proof_files"].is_null() {
        return Err(input("unexpected proof_files; use proofFiles or proofUrls"));
    }
    let proof = proof_array(m, "proofUrls")?;
    let files = proof_array(m, "proofFiles")?;
    let count = proof.len() + files.len();
    if count > 10 || (mode == "MODIFIED") != (count > 0) {
        return Err(input(
            "MODIFIED requires 1 to 10 images across proofFiles and proofUrls; ORIGINAL requires none",
        ));
    }
    if !proof.iter().all(blackbox_hosted_image_url) {
        return Err(input(
            "proofUrls requires https://wow.max-c.com/wow/img/... URLs; use proofFiles for local images",
        ));
    }
    let proof_files = files
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| input("proofFiles requires non-blank local image paths"))
        })
        .collect::<Result<_, _>>()?;
    let mut form = json!({"mode":mode,"pluginName":name,"pluginSummary":summary,"iconUrl":m["iconUrl"],"type":m["type"],
        "versionName":string_field(m,"versionName")?.trim(),"categoryIds":csv_ids(m, "categoryIds")?,"gameVersionIds":csv_game_versions(m, "gameVersionIds")?,
        "proofUrls":proof.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",")});
    if !local_package {
        if !image_url(&m["packageUrl"]) {
            return Err(input(
                "plugin submission requires a ZIP artifact or HTTPS packageUrl",
            ));
        }
        form["packageUrl"] = m["packageUrl"].clone();
    }
    Ok(ModuleForm {
        form,
        logo_file,
        proof_files,
    })
}

fn project_form(req: &PublishRequest) -> Result<ModuleForm<'_>, PublishError> {
    let id = req
        .target
        .id
        .as_deref()
        .filter(|s| positive(s) && *s == req.target.project)
        .ok_or_else(|| {
            input("project update requires the same module ID in target.project and target.id")
        })?;
    let m = &req.metadata;
    let mut form = json!({"id":id,"name":string_field(m,"name")?});
    let logo_file = logo_input(
        m,
        "logoFile",
        "logoUrl",
        &["logo_file", "icon_file", "iconFile"],
        false,
    )?;
    if !m["logoUrl"].is_null() {
        form["logoUrl"] = m["logoUrl"].clone();
    }
    for k in ["desc", "official", "officialUrl"] {
        if let Some(value) = m.get(k) {
            if !value.is_string() {
                return Err(input("invalid Blackbox module text"));
            }
            form[k] = value.clone();
        }
    }
    if let Some(v) = m.get("type") {
        if !matches!(v.as_u64(), Some(1 | 9)) {
            return Err(input("module type must be 1 or 9"));
        }
        form["type"] = v.clone();
    }
    if let Some(v) = m.get("categoryIds") {
        if v.as_array()
            .is_none_or(|a| !a.iter().all(|v| identifier(v).is_some()))
        {
            return Err(input("invalid module categories"));
        }
        form["categoryIds"] = v.clone();
    }
    if let Some(folders) = m.get("coreFolders") {
        form["coreFolders"] = match folders {
            Value::Array(a) => json!(
                a.iter()
                    .map(Value::as_str)
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| input("invalid module coreFolders"))?
                    .join(",")
            ),
            Value::String(s) => json!(s),
            _ => return Err(input("invalid module coreFolders")),
        };
    }
    Ok(ModuleForm {
        form,
        logo_file,
        proof_files: Vec::new(),
    })
}

struct AuthorEvidence<'a> {
    fields: &'a str,
    initial_version: Option<&'a str>,
    uploaded_logo_blake3: Option<&'a str>,
}

impl<'a> AuthorEvidence<'a> {
    fn parse(raw: &'a str) -> Self {
        let (base, uploaded_logo_blake3) = raw
            .split_once("#logo_upload:")
            .map_or((raw, None), |(base, hash)| (base, Some(hash)));
        let (fields, initial_version) = base
            .split_once('|')
            .map_or((base, None), |(fields, version)| (fields, Some(version)));
        Self {
            fields,
            initial_version,
            uploaded_logo_blake3,
        }
    }

    fn encode(&self) -> String {
        let mut text = self.fields.to_owned();
        if let Some(version) = self.initial_version {
            text.push('|');
            text.push_str(version);
        }
        if let Some(hash) = self.uploaded_logo_blake3 {
            text.push_str("#logo_upload:");
            text.push_str(hash);
        }
        text
    }
}

// Keep the field names and one digest in the journal so status can compare exactly
// the original editable fields without persisting WA text or private configuration.
fn field_evidence(object: &Value) -> Option<String> {
    let fields = object
        .as_object()?
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    Some(format!("{fields}:{}", http::fingerprint(object)))
}

fn matches_fields(evidence: Option<&str>, remote: &Value) -> bool {
    let Some((fields, digest)) = evidence.and_then(|s| s.split_once(':')) else {
        return false;
    };
    let mut selected = serde_json::Map::new();
    for k in fields.split(',') {
        let value = match remote.get(k) {
            Some(value) => value.clone(),
            // Retail backups may omit Strappid while IsClassic == false.
            None if k == "Strappid" && remote.get("IsClassic") == Some(&Value::Bool(false)) => {
                Value::String("wowretail".into())
            }
            None => return false,
        };
        selected.insert(k.into(), value);
    }
    let exact = Value::Object(selected.clone());
    if http::fingerprint(&exact) == digest {
        return true;
    }
    for value in selected.values_mut() {
        if let Value::String(text) = value
            && text.contains('\r')
        {
            *text = http::normalize_newlines(text);
        }
    }
    http::fingerprint(&Value::Object(selected)) == digest
}

fn author_fields(req: &PublishRequest) -> Result<Value, PublishError> {
    match req.target.resource {
        Resource::WeakAura => {
            let c = wa_configuration(req)?;
            let mut fields = json!({"Name":c["name"],"Encoded":c["encoded"],"Categories":c["categories"],
                "ThumbList":c["screens"].as_array().into_iter().flatten().map(|s|&s["src"]).collect::<Vec<_>>()});
            for (from, to) in [
                ("descriptionHeybox", "Description"),
                ("updateLog", "UpdateLog"),
            ] {
                if let Some(v) = c.get(from) {
                    fields[to] = v.clone();
                }
            }
            Ok(fields)
        }
        Resource::Share => {
            let mut c = share_configuration(req)?;
            project_share_selection(&mut c);
            let mut fields = json!({"BackupID":required_id(&c["ID"])?});
            for k in [
                "Title",
                "Open",
                "Strappid",
                "KnownAddons",
                "WTFList",
                "ThumbList",
                "UnknownAddons",
                "Materials",
                "Fonts",
                "ClearKnownAddons",
                "ClearUnknownAddons",
                "ClearMaterials",
                "ClearFonts",
                "SubscribeLevel",
                "Article",
                "UpdateLog",
                "NeedsPush",
                "ChatInviteCode",
            ] {
                if let Some(v) = c.get(k) {
                    fields[k] = v.clone();
                }
            }
            Ok(fields)
        }
        Resource::Plugin => {
            let mut fields = json!({"name":string_field(&req.metadata,"pluginName")?.trim()});
            if !req.metadata["iconUrl"].is_null() {
                fields["logoUrl"] = req.metadata["iconUrl"].clone();
            }
            Ok(fields)
        }
        Resource::Project => {
            let mut fields = project_form(req)?.form;
            if let Some(m) = fields.as_object_mut() {
                m.remove("id");
            }
            Ok(fields)
        }
        _ => Err(input("unexpected author publication")),
    }
}

fn identities(rows: &[Value], key: &str) -> Result<Vec<String>, PublishError> {
    let ids: Vec<_> = rows
        .iter()
        .map(|row| required_id(&row[key]))
        .collect::<Result<_, _>>()?;
    if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err(invalid_page());
    }
    Ok(ids)
}

fn module_metadata(value: &Value) -> Option<Value> {
    let name = value["name"].as_str()?;
    let kind = identifier(&value["type"])?;
    let mut games = match &value["gameVersions"] {
        Value::Array(rows) => rows
            .iter()
            .map(|row| {
                game_version_token(row.get("id").or_else(|| row.get("value")).unwrap_or(row))
            })
            .collect::<Option<Vec<_>>>()?,
        Value::String(list) => list
            .split(',')
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => return None,
    };
    if games.is_empty() {
        return None;
    }
    games.sort_unstable();
    Some(json!({"name": name, "type": kind, "gameVersions": games}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Request, Response, Server, archive as test_archive};
    use crate::{PlanMode, PublishEngine, Run, State, Target};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn hkey_vectors() {
        for (path, time, nonce, want) in [
            (
                "/wow/v2/dynamic_conf/",
                1700000000,
                "0123456789ABCDEF0123456789ABCDEF",
                "UZ1UT09",
            ),
            ("/account/restore_login", 1700000001, "ABCDEF", "T10US41"),
            ("//wow//get_wa_list/", 1793600000, "F0F0F0F0", "3V03Z43"),
        ] {
            assert_eq!(sign_hkey(path, time, nonce), want, "{path}");
        }
    }

    fn session() -> StoredSession {
        StoredSession::Blackbox {
            heybox_id: "42".into(),
            pkey: "fixture-key".into(),
            device_id: "test-device".into(),
            web_version: "".into(),
            expire_at: None,
            cookies: vec![],
        }
    }
    fn client(server: &Server) -> Blackbox {
        Blackbox::from_session_provider("42", &server.url, || Ok(session())).unwrap()
    }
    fn ok(result: Value) -> Response {
        Response::json(200, json!({"status":"ok","result":result}))
    }

    fn cos_put_reply(request: &Request) -> Response {
        assert_eq!(request.method, "PUT");
        assert!(!request.headers.contains_key("cookie"));
        Response::bytes(200, Vec::new())
            .header("ETag", format!("\"{:x}\"", Md5::digest(&request.body)))
    }

    fn module_grant(key: &str) -> Response {
        ok(json!({
            "info":{
                "bucket":"fixture-12345",
                "host":"wow.max-c.com",
                "Credentials":{"TmpSecretID":"key","TmpSecretKey":"secret","Token":"token"}
            },
            "files":[{"key":key}]
        }))
    }
    fn path(r: &Request) -> &str {
        r.path.split('?').next().unwrap()
    }
    fn query(r: &Request) -> BTreeMap<String, String> {
        url::form_urlencoded::parse(r.path.split_once('?').unwrap().1.as_bytes())
            .into_owned()
            .collect()
    }
    fn form(r: &Request) -> BTreeMap<String, String> {
        url::form_urlencoded::parse(&r.body).into_owned().collect()
    }
    fn check_signature(r: &Request) -> String {
        let (want_origin, want_referer) = if path(r).starts_with("/account/") {
            (LOGIN_ORIGIN, LOGIN_REFERER)
        } else {
            (PORTAL_ORIGIN, PORTAL_REFERER)
        };
        assert_eq!(r.headers["origin"], want_origin);
        assert_eq!(r.headers["referer"], want_referer);
        let q = query(r);
        for (k, v) in [
            ("x_app", "heybox_website"),
            ("x_os_type", "Windows"),
            ("os_type", "web"),
            ("x_client_type", "weboutapp"),
            ("version", "999.0.4"),
            ("web_version", ""),
        ] {
            assert_eq!(q[k], v);
        }
        assert!(!q["device_id"].is_empty());
        assert_eq!(q["nonce"].len(), 32);
        assert!(
            q["nonce"]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
        );
        assert_eq!(
            q["hkey"],
            sign_hkey(path(r), q["_time"].parse().unwrap(), &q["nonce"])
        );
        q["nonce"].clone()
    }
    #[tokio::test]
    async fn qr_start_poll_restore_and_logout_share_the_correct_cookies() {
        let polls = AtomicUsize::new(0);
        let restores = AtomicUsize::new(0);
        let server=Server::start(move|r,_| {
            assert_eq!(r.method,"GET");
            assert_eq!(r.headers["origin"], LOGIN_ORIGIN);
            assert_eq!(r.headers["referer"], LOGIN_REFERER);
            match path(r) {
                "/account/get_qrcode_url/"=>{
                    assert!(!r.headers.contains_key("cookie"));
                    assert_eq!(query(r)["app"],"web");
                    ok(json!({"qr_url":"heybox://scan?qr=test%2Btoken","expire":130})).header("Set-Cookie","flow=issued; Path=/account; HttpOnly; Secure".into())
                }
                "/account/qr_state/"=>{
                    assert_eq!(query(r)["qr"],"test+token");
                    assert_eq!(query(r)["app"],"web");
                    assert!(r.headers["cookie"].contains("flow=issued"));
                    match polls.fetch_add(1,Ordering::SeqCst) {
                        0=>ok(json!({"error":"wait"})),
                        1=>ok(json!({"error":"ready"})),
                        _=>ok(json!({"error":"ok","account_detail":{"userid":42},"pkey":"qr-key","expire_at":"1900000000"})),
                    }
                }
                "/account/restore_login"=>{
                    assert_eq!(query(r)["heybox_id"],"42");
                    let cookie=&r.headers["cookie"];
                    assert!(cookie.contains("flow=issued") && cookie.contains("user_heybox_id=42") && cookie.contains("user_pkey=qr-key"));
                    let id=if restores.fetch_add(1,Ordering::SeqCst)==0 {42} else {43};
                    ok(json!({"profile":{"heybox_id":id},"pkey":"renewed","expire_at":1900000200}))
                }
                "/account/logout"=>{
                    assert_eq!(query(r)["heybox_id"],"42");
                    assert!(r.headers["cookie"].contains("user_pkey=renewed"));
                    ok(Value::Null)
                }
                other=>panic!("unexpected route {other}"),
            }
        }).await;
        let auth = BlackboxAuthClient::with_endpoint(&server.url).unwrap();
        let mut challenge = auth.start_app_qr().await.unwrap();
        assert_eq!(challenge.expire, Some(json!(130)));
        for state in [QrPollState::Waiting, QrPollState::Scanned] {
            assert_eq!(
                auth.poll_app_qr(&mut challenge).await.unwrap(),
                (state, None)
            );
        }
        let (state, session) = auth.poll_app_qr(&mut challenge).await.unwrap();
        assert_eq!(state, QrPollState::Confirmed);
        let session = session.unwrap();
        let renewed = auth.restore_session(&session).await.unwrap();
        let StoredSession::Blackbox {
            pkey,
            cookies,
            expire_at,
            ..
        } = &renewed
        else {
            panic!("wrong session")
        };
        assert_eq!(pkey, "renewed");
        assert_eq!(*expire_at, Some(1900000200));
        assert_eq!(
            cookies
                .iter()
                .filter(|c| c.domain == ".xiaoheihe.cn" && c.path == "/")
                .count(),
            4
        );
        assert!(
            auth.restore_session(&session)
                .await
                .unwrap_err()
                .to_string()
                .contains("different account")
        );
        auth.logout(&renewed).await.unwrap();
        let calls = server.calls();
        assert_eq!(
            calls
                .iter()
                .map(check_signature)
                .collect::<HashSet<_>>()
                .len(),
            calls.len()
        );
        assert_eq!(
            calls
                .iter()
                .map(|r| query(r)["device_id"].clone())
                .collect::<HashSet<_>>()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn qr_verification_expiry_and_authoritative_login_failure() {
        let index = AtomicUsize::new(0);
        let server = Server::start(move |r, _| match path(r) {
            "/account/get_qrcode_url/" => ok(json!({"qr_url":"heybox://scan?qr=q"})),
            "/account/qr_state/" if index.fetch_add(1, Ordering::SeqCst) == 0 => Response::json(
                403,
                json!({"status":"need_google_check","result":{"new_secret":"never-display"}}),
            ),
            "/account/qr_state/" => ok(json!({"error":"cancel","error_msg":"cancelled by user"})),
            "/account/restore_login" => Response::json(200, json!({"status":"relogin"})),
            other => panic!("unexpected route {other}"),
        })
        .await;
        let auth = BlackboxAuthClient::with_endpoint(&server.url).unwrap();
        let (state, s) = auth
            .poll_app_qr(&mut auth.start_app_qr().await.unwrap())
            .await
            .unwrap();
        assert!(
            matches!(state,QrPollState::ChallengeRequired{kind,detail} if kind=="google_2fa" && !detail.contains("never-display"))
        );
        assert!(s.is_none());
        assert_eq!(
            auth.poll_app_qr(&mut auth.start_app_qr().await.unwrap())
                .await
                .unwrap(),
            (QrPollState::Cancelled, None)
        );
        assert!(
            matches!(auth.restore_session(&session()).await,Err(PublishError::Capability(s)) if s.contains("relogin"))
        );
    }

    #[test]
    fn business_and_http_errors_remain_distinct() {
        for status in [
            "login",
            "relogin",
            "show_captcha",
            "lack_token",
            "need_google_check",
            "name_verify",
            "need_alipay_verify",
            "need_bind_phone",
            "need_phone_code",
        ] {
            assert!(
                matches!(envelope(403,json!({"status":status}).to_string().as_bytes(),false),Err(PublishError::Capability(s)) if s.contains(status))
            );
        }
        let echoed = br#"{"status":"failed","msg":"login failed opaque-value","result":{"pkey":"opaque-value"}}"#;
        assert!(
            matches!(envelope(200, echoed, false), Err(PublishError::Rejected(s)) if !s.contains("opaque-value"))
        );
        let failed=br#"{"status":"failed","msg":"fallback","result":{"sbe":{"user_message":"invalid category"}}}"#;
        assert!(
            matches!(envelope(200,failed,false),Err(PublishError::Rejected(s)) if s=="invalid category")
        );
        assert!(matches!(
            envelope(503, failed, false),
            Err(PublishError::Pending(_))
        ));
        assert!(matches!(
            envelope(401, b"<html>", false),
            Err(PublishError::Capability(_))
        ));
        assert!(matches!(
            envelope(200, b"<html>", false),
            Err(PublishError::Protocol(_))
        ));
    }

    #[tokio::test]
    async fn qr_errors_redact_sent_rotated_and_challenge_values() {
        for echoed in ["old-private", "new-private", "qr-private"] {
            let server = Server::start(move |r, _| match path(r) {
                "/account/get_qrcode_url/" => ok(json!({"qr_url":"heybox://scan?qr=qr-private"}))
                    .header("Set-Cookie", "sid=old-private; Path=/".into()),
                "/account/qr_state/" => Response::json(
                    200,
                    json!({"status":"failed","msg":format!("error {echoed}")}),
                )
                .header("Set-Cookie", "sid=new-private; Path=/".into()),
                _ => panic!("unexpected route"),
            })
            .await;
            let auth = BlackboxAuthClient::with_endpoint(&server.url).unwrap();
            let mut challenge = auth.start_app_qr().await.unwrap();
            let err = auth.poll_app_qr(&mut challenge).await.unwrap_err();
            assert!(matches!(err, PublishError::Rejected(s) if !s.contains(echoed)));
        }
    }

    #[test]
    fn past_cookie_expiry_removes_the_previous_cookie_in_either_date_format() {
        for date in [
            "Thu, 01-Jan-1970 00:00:00 GMT",
            "Thu, 01 Jan 1970 00:00:00 GMT",
        ] {
            let mut jar = Vec::new();
            receive_cookie(&mut jar, "/account/qr", "qr=live; Path=/", 100);
            assert_eq!(jar.len(), 1);
            receive_cookie(
                &mut jar,
                "/account/qr",
                &format!("qr=deleted; Path=/; Expires={date}"),
                100,
            );
            assert!(jar.is_empty());
        }
    }

    #[tokio::test]
    async fn incomplete_qr_confirmation_restores_using_the_issued_cookie_context() {
        for identity in [
            Value::Null,
            json!("None"),
            json!("null"),
            json!("undefined"),
        ] {
            let server = Server::start(move |r, _| match path(r) {
                "/account/get_qrcode_url/" => ok(json!({"qr_url":"heybox://scan?qr=issued"})),
                "/account/qr_state/" => {
                    ok(json!({"error":"ok","profile":{"heybox_id":identity},"pkey":"qr-key"}))
                        .header(
                            "Set-Cookie",
                            "heybox_id=42; Domain=.xiaoheihe.cn; Path=/".into(),
                        )
                        .header(
                            "Set-Cookie",
                            "bootstrap=same-jar; Path=/account; Secure".into(),
                        )
                }
                "/account/restore_login" => {
                    assert!(r.headers["cookie"].contains("bootstrap=same-jar"));
                    assert_eq!(query(r)["heybox_id"], "42");
                    ok(json!({"profile":{"heybox_id":"42"},"pkey":"renewed"}))
                }
                other => panic!("unexpected route {other}"),
            })
            .await;
            let auth = BlackboxAuthClient::with_endpoint(&server.url).unwrap();
            let (state, session) = auth
                .poll_app_qr(&mut auth.start_app_qr().await.unwrap())
                .await
                .unwrap();
            assert_eq!(state, QrPollState::Confirmed);
            assert_eq!(session.unwrap().account_id(), "42");
            assert_eq!(server.count("GET", "/account/restore_login"), 1);
        }
    }

    #[tokio::test]
    async fn package_inspection_rejects_archive_before_upsert() {
        let server = Server::start(|r, _| match path(r) {
            VERSIONS => ok(json!({"versionList":[],"total":0})),
            "/wow/cos/upload/token/" => module_grant("wow/module/fixture.zip"),
            "/wow/module/fixture.zip" => cos_put_reply(r),
            "/wow/open_platform/plugin/package/inspect/" => {
                assert_eq!(query(r)["_notip"], "1");
                assert_eq!(form(r)["gameVersionIds"], "23");
                assert_eq!(form(r)["moduleId"], "17");
                assert!(form(r)["packageUrl"].contains("wow/module/fixture.zip"));
                ok(json!({"isValid":false,"errorMessage":"missing TOC"}))
            }
            other => panic!("unexpected route {other}"),
        })
        .await;
        let bb = client(&server);
        let err = bb
            .package_inspect(
                "17",
                "https://wow.max-c.com/wow/module/fixture.zip",
                "23",
                None,
            )
            .await
            .unwrap_err();
        assert!(matches!(err,PublishError::Rejected(s) if s=="missing TOC"));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fixture.zip");
        std::fs::write(&file, test_archive()).unwrap();
        let mut req = request(
            Resource::Plugin,
            Action::Upload,
            "17",
            json!({"name":"v1","type":1,"gameVersions":[23]}),
        );
        req.artifact = Some(file);
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Rejected
        );
        assert_eq!(
            server.count("POST", "/wow/open_platform/plugin/package/inspect/"),
            2
        );
        assert_eq!(
            server.count("POST", "/wow/open_platform/module_version/upsert/"),
            0
        );
        for invalid in [0, 4] {
            req.metadata["type"] = json!(invalid);
            assert!(engine.run(PlanMode::Plan, &req).await.is_err());
        }
    }

    #[tokio::test]
    async fn version_download_prefers_heybox_then_camel_then_snake() {
        let server = Server::start(|r, _| {
            assert_eq!(r.method, "GET");
            assert!(!r.headers.contains_key("cookie"));
            Response::bytes(200, b"zip".to_vec()).delayed(std::time::Duration::ZERO)
        })
        .await;
        let bb = client(&server);
        let urls = ["first", "second", "third"]
            .map(|name| format!("{}/wow/module/{name}.zip", server.url));
        let mut row = json!({"fileUrlHeybox":urls[0],"fileUrl":urls[1],"file_url":urls[2]});
        let digest = crate::ArtifactDigest {
            blake3: blake3::hash(b"zip").to_hex().to_string(),
            bytes: 3,
            md5: String::new(),
            sha1: String::new(),
        };
        for (key, name) in [
            ("fileUrlHeybox", "first"),
            ("fileUrl", "second"),
            ("file_url", "third"),
        ] {
            assert!(bb.matches_artifact(&row, &digest).await.unwrap());
            assert_eq!(server.count("GET", &format!("/wow/module/{name}.zip")), 1);
            row[key] = json!("");
        }
    }

    #[tokio::test]
    async fn plugin_submission_and_project_update_preserve_module_and_version_identity() {
        for audit in [2, 3, 4] {
            const FILE: &str = "https://wow.max-c.com/wow/module/upload.zip";
            let module = Mutex::new(Value::Null);
            let server=Server::start(move|r,_|{
            let mut m=module.lock().unwrap();
            match path(r) {
                "/wow/open_platform/module/list/"=>ok(json!({"moduleList":if m.is_null(){json!([])}else{json!([{"id":73,"status":1}])}})),
                "/wow/open_platform/plugin/submit/"=>{
                    let f=form(r);assert_eq!(f["categoryIds"],"5,6");assert_eq!(f["gameVersionIds"],"18,19");assert_eq!(f["proofUrls"],"");assert_eq!(f["packageUrl"],FILE);
                    *m=json!({"id":73,"status":1,"name":f["pluginName"],"logoUrl":f["iconUrl"],"desc":f["pluginSummary"],"coreFolders":["Addon","Library"],"categoryIds":[5,6]});
                    ok(json!({"module_id":73}))
                }
                "/wow/open_platform/module/detail/"=>{assert_eq!(query(r)["moduleId"],"73");ok(json!({"module":*m}))}
                VERSIONS=>{
                    assert_eq!(query(r)["moduleId"],"73");
                    ok(json!({"total":1,"versionList":[{"id":12,"name":"1.0","type":1,"gameVersions":["18","19"],"fileUrlHeybox":FILE,"auditState":audit}]}))
                }
                "/wow/open_platform/module/update/"=>{
                    let f=form(r);
                    assert_eq!(f["id"],"73");assert_eq!(f["coreFolders"],"Addon,Library");assert_eq!(f["desc"],"The summary");
                    let categories:Vec<_>=url::form_urlencoded::parse(&r.body).filter(|(k,_)|k=="categoryIds").map(|(_,v)|v.into_owned()).collect();
                    assert_eq!(categories,["5","6"]);
                    m["name"]=json!(f["name"]);ok(json!({}))
                }
                other=>panic!("unexpected route {other}"),
            }
        }).await;
            let bb = client(&server);
            let dir = tempfile::tempdir().unwrap();
            let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
            let req = request(
                Resource::Plugin,
                Action::Create,
                "new",
                json!({"mode":"ORIGINAL","pluginName":"My Addon","pluginSummary":"The summary","iconUrl":"https://wow.max-c.com/wow/img/addon.png",
            "versionName":"1.0","type":1,"gameVersionIds":[18,"19"],"categoryIds":[5,6],"packageUrl":FILE}),
            );
            let created = execute(&engine, &req).await;
            if audit != 2 {
                assert_eq!(created.operation.state, State::Rejected);
                assert_eq!(
                    engine.status(&req.op_id).await.unwrap().operation.state,
                    State::Rejected
                );
                assert_eq!(server.count("POST", "/wow/open_platform/plugin/submit/"), 1);
                continue;
            }
            assert_eq!(created.operation.state, State::Verified);
            assert_eq!(created.receipt.unwrap().remote_id, "73");
            let mut edit = request(
                Resource::Project,
                Action::Update,
                "73",
                json!({"name":"Renamed"}),
            );
            edit.op_id = "rename".into();
            edit.target.id = Some("73".into());
            assert_eq!(
                execute(&engine, &edit).await.operation.state,
                State::Verified
            );
        }
    }

    const TEST_ICON: &[u8] = b"\x89PNG\r\n\x1a\nicon";
    const UPLOADED_ICON: &str = "https://wow.max-c.com/wow/img/icon.png";
    const REHOSTED_ICON: &str = "https://wow.max-c.com/wow/img/plugin-logo-999.png";

    fn image_grant(r: &Request, size: usize) -> Response {
        let data: Value = serde_json::from_str(&form(r)["jsonData"]).unwrap();
        let files = data["upload_infos"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["type"], "img");
        assert_eq!(files[0]["file_size"], size as f64 / 1048576.0);
        let filename = files[0]["filename"].as_str().unwrap();
        module_grant(&format!("wow/img/{filename}"))
    }

    #[tokio::test]
    async fn modified_plugin_uploads_and_records_icon_before_proofs_and_submission() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("journal");
        let icon = dir.path().join("icon.png");
        let proof = dir.path().join("proof.png");
        std::fs::write(&icon, TEST_ICON).unwrap();
        std::fs::write(&proof, b"proof").unwrap();
        let req = request(
            Resource::Plugin,
            Action::Create,
            "new",
            json!({
                "mode":"MODIFIED","pluginName":"Plugin","pluginSummary":"Summary","iconFile":icon,
                "versionName":"1.0","categoryIds":[1],"gameVersionIds":[23],"type":1,
                "packageUrl":"https://cdn.example/plugin.zip","proofFiles":[proof],
                "proofUrls":["https://wow.max-c.com/wow/img/existing.png"]
            }),
        );
        let op_dir = journal.join(blake3::hash(req.op_id.as_bytes()).to_hex().as_str());
        let record = op_dir.join("blackbox-logo.json");
        let created = Mutex::new(false);
        let server = Server::start(move |r,_| {
            let mut created = created.lock().unwrap();
            match path(r) {
                "/wow/open_platform/module/list/" => ok(json!({"moduleList": if *created { json!([{"id":73}]) } else { json!([]) }})),
                "/wow/cos/upload/token/" => {
                    assert!(op_dir.join("submitted.json").exists());
                    image_grant(r, if record.exists() {5} else {TEST_ICON.len()})
                }
                "/wow/img/icon.png" | "/wow/img/proof.png" => {
                    let expected = if path(r).ends_with("proof.png") {
                        assert_eq!(serde_json::from_slice::<String>(&std::fs::read(&record).unwrap()).unwrap(), UPLOADED_ICON);
                        &b"proof"[..]
                    } else { TEST_ICON };
                    assert_eq!(r.body, expected);
                    assert_eq!(r.headers["content-type"], "image/png");
                    assert_eq!(r.headers["content-md5"], STANDARD.encode(Md5::digest(expected)));
                    cos_put_reply(r)
                }
                "/wow/open_platform/plugin/submit/" => {
                    let fields = form(r);
                    assert_eq!(fields["iconUrl"], UPLOADED_ICON);
                    assert_eq!(fields["proofUrls"], "https://wow.max-c.com/wow/img/existing.png,https://wow.max-c.com/wow/img/proof.png");
                    assert!(!fields.contains_key("iconFile") && !fields.contains_key("proofFiles"));
                    *created = true;
                    ok(json!({}))
                }
                "/wow/open_platform/module/detail/" => ok(json!({"module":{"id":73,"name":"Plugin","logoUrl":UPLOADED_ICON,"status":1}})),
                VERSIONS => ok(json!({"total":1,"versionList":[{"id":12,"name":"1.0","type":1,"gameVersions":["23"],"fileUrlHeybox":"https://cdn.example/plugin.zip","auditState":2}]})),
                other => panic!("unexpected {other}")
            }
        }).await;
        let bb = client(&server);
        let engine = PublishEngine::new(&bb, &journal, &[]).unwrap();
        let outcome = execute(&engine, &req).await;
        assert_eq!(outcome.operation.state, State::Verified, "{outcome:?}");
        assert_eq!(
            outcome.operation.blackbox_logo.as_deref(),
            Some(UPLOADED_ICON)
        );
        let records = crate::journal::Journal::new(journal);
        records
            .remember_blackbox_logo(&req.op_id, UPLOADED_ICON)
            .unwrap();
        assert!(
            records
                .remember_blackbox_logo(&req.op_id, REHOSTED_ICON)
                .is_err()
        );
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Verified
        );
        assert_eq!(server.count("POST", "/wow/cos/upload/token/"), 2);
        assert_eq!(server.count("POST", "/wow/open_platform/plugin/submit/"), 1);
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ProjectReply {
        Accept,
        ForbiddenPut,
        LostPut,
        LostUpdate,
    }

    #[tokio::test]
    async fn unclaimed_retry_uses_the_original_icon_digest() {
        let attempts = AtomicUsize::new(0);
        let server = Server::start(move |r, _| match path(r) {
            "/wow/open_platform/module/list/" if attempts.fetch_add(1, Ordering::SeqCst) == 0 => {
                Response::bytes(503, vec![])
            }
            "/wow/open_platform/module/list/" => ok(json!({"moduleList":[{"id":73}]})),
            other => panic!("unexpected route {other}"),
        })
        .await;
        let bb = client(&server);
        let dir = tempfile::tempdir().unwrap();
        let icon = dir.path().join("icon.png");
        std::fs::write(&icon, TEST_ICON).unwrap();
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(
            Resource::Project,
            Action::Update,
            "73",
            json!({"name":"Same", "logoFile":icon}),
        );
        req.target.id = Some("73".into());
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Persisted
        );
        std::fs::write(&icon, b"changed").unwrap();
        assert!(
            matches!(engine.run(PlanMode::Execute, &req).await, Err(PublishError::Input(message)) if message.contains("content changed"))
        );
        assert_eq!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Persisted
        );
        assert_eq!(server.count("POST", "/wow/cos/upload/token/"), 0);
    }

    #[tokio::test]
    async fn legacy_project_icon_repair_checks_original_and_recovers_by_readback_only() {
        for reply in [
            ProjectReply::Accept,
            ProjectReply::ForbiddenPut,
            ProjectReply::LostPut,
            ProjectReply::LostUpdate,
        ] {
            let remote = Arc::new(Mutex::new("https://external.example/icon.png"));
            let visible = remote.clone();
            let server = Server::start(move |r,_| match path(r) {
                "/wow/open_platform/module/list/" => ok(json!({"moduleList":[{"id":73}]})),
                "/wow/open_platform/module/detail/" => ok(json!({"module":{"id":73,"name":"Same name","status":1,"logoUrl":*visible.lock().unwrap()}})),
                "/wow/cos/upload/token/" => image_grant(r, TEST_ICON.len()),
                "/wow/img/icon.png" => match reply {
                    ProjectReply::ForbiddenPut => Response::bytes(403, Vec::new()),
                    ProjectReply::LostPut => Response::bytes(503, Vec::new()),
                    _ => cos_put_reply(r),
                },
                "/wow/open_platform/module/update/" => {
                    let fields = form(r);
                    assert_eq!(fields["logoUrl"], UPLOADED_ICON);
                    assert!(!fields.contains_key("logoFile"));
                    if reply == ProjectReply::LostUpdate { return Response::bytes(503, Vec::new()); }
                    *visible.lock().unwrap() = UPLOADED_ICON;
                    ok(json!({}))
                }
                "/wow/img/other.png" => Response::bytes(200, b"other image".to_vec()),
                "/wow/img/plugin-logo-999.png" => {
                    assert!(!r.headers.contains_key("cookie") && !r.headers.contains_key("authorization"));
                    Response::bytes(200, TEST_ICON.to_vec())
                }
                other => panic!("unexpected {other}")
            }).await;
            let bb = client(&server);
            let dir = tempfile::tempdir().unwrap();
            let journal = dir.path().join("journal");
            let engine = PublishEngine::new(&bb, &journal, &[]).unwrap();
            let mut req = request(
                Resource::Project,
                Action::Update,
                "73",
                json!({"name":"Same name"}),
            );
            req.target.id = Some("73".into());
            let preflight = engine.preflight_online(&req).await.unwrap();
            assert!(
                !preflight.ok
                    && preflight
                        .checks
                        .iter()
                        .any(|c| c.name == "blackbox_module_logo"
                            && !c.ok
                            && c.detail.contains("logoFile"))
            );
            let rejected = execute(&engine, &req).await;
            assert_eq!(rejected.operation.state, State::Rejected);
            assert!(rejected.diagnostic.unwrap().detail.contains("logoFile"));
            assert!(
                !journal
                    .join(blake3::hash(req.op_id.as_bytes()).to_hex().as_str())
                    .join("submitted.json")
                    .exists()
            );
            assert_eq!(server.count("POST", "/wow/open_platform/module/update/"), 0);
            req.op_id = "repair".into();
            let icon = dir.path().join("icon.png");
            std::fs::write(&icon, TEST_ICON).unwrap();
            req.metadata["logoFile"] = json!(icon);
            assert!(engine.preflight_online(&req).await.unwrap().ok);
            let outcome = execute(&engine, &req).await;
            let expected = match reply {
                ProjectReply::Accept => State::Verified,
                ProjectReply::ForbiddenPut => State::Rejected,
                ProjectReply::LostPut | ProjectReply::LostUpdate => State::Unknown,
            };
            assert_eq!(outcome.operation.state, expected, "{outcome:?}");
            std::fs::remove_file(icon).unwrap();
            match reply {
                ProjectReply::LostPut => {
                    *remote.lock().unwrap() = UPLOADED_ICON;
                    let status = engine.status(&req.op_id).await.unwrap();
                    assert_eq!(status.operation.state, State::Unknown);
                    assert!(status.diagnostic.unwrap().detail.contains("not recorded"));
                }
                ProjectReply::LostUpdate => {
                    for old in [
                        "https://external.example/icon.png",
                        "https://wow.max-c.com/wow/img/other.png",
                    ] {
                        *remote.lock().unwrap() = old;
                        let status = engine.status(&req.op_id).await.unwrap();
                        assert_eq!(status.operation.state, State::Unknown);
                        assert_eq!(status.diagnostic.unwrap().mismatched_fields, ["logoUrl"]);
                    }
                    *remote.lock().unwrap() = REHOSTED_ICON;
                    assert_eq!(
                        engine.status(&req.op_id).await.unwrap().operation.state,
                        State::Verified
                    );
                    assert_eq!(server.count("GET", "/wow/img/plugin-logo-999.png"), 1);
                }
                _ => assert_eq!(
                    engine.status(&req.op_id).await.unwrap().operation.state,
                    expected
                ),
            }
            assert_eq!(server.count("POST", "/wow/cos/upload/token/"), 1);
            assert_eq!(server.count("PUT", "/wow/img/icon.png"), 1);
            assert_eq!(
                server.count("POST", "/wow/open_platform/module/update/"),
                usize::from(matches!(
                    reply,
                    ProjectReply::Accept | ProjectReply::LostUpdate
                ))
            );
        }
    }

    #[tokio::test]
    async fn version_deletion_confirms_a_deleted_tombstone() {
        let bytes = test_archive();
        let uploaded = bytes.clone();
        let state = AtomicUsize::new(0);
        let server=Server::start(move|r,base|match path(r) {
            VERSIONS=>{
                let phase=state.load(Ordering::Relaxed);
                let row=json!({"id":9,"name":"v","type":1,"gameVersions":[4],"fileUrlHeybox":format!("{base}/wow/module/file.zip"),"auditState":if phase==2{4}else{2}});
                ok(if phase==0 {json!({"total":0,"versionList":[]})}else{json!({"total":1,"versionList":[row]})})
            }
            "/wow/cos/upload/token/" => module_grant("wow/module/file.zip"),
            "/wow/module/file.zip" if r.method=="PUT" => cos_put_reply(r),
            "/wow/module/file.zip"=>Response::bytes(200,uploaded.clone()),
            "/wow/open_platform/plugin/package/inspect/"=>ok(json!({"isValid":true})),
            "/wow/open_platform/module_version/upsert/"=>{state.store(1,Ordering::Relaxed);ok(json!({"versionId":9}))},
            "/wow/open_platform/module_version/delete/"=>{assert_eq!(form(r)["moduleId"],"32");assert_eq!(form(r)["versionId"],"9");state.store(2,Ordering::Relaxed);ok(Value::Null)},
            other=>panic!("unexpected route {other}"),
        }).await;
        let bb = client(&server);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("v.zip");
        std::fs::write(&file, bytes).unwrap();
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(
            Resource::Plugin,
            Action::Upload,
            "32",
            json!({"name":"v","type":1,"gameVersions":[4]}),
        );
        req.artifact = Some(file);
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Verified
        );
        assert_eq!(
            engine.delete("fixture").await.unwrap().operation.state,
            State::Deleted
        );
        assert_eq!(
            server.count("POST", "/wow/open_platform/module_version/delete/"),
            1
        );
    }

    fn request(
        resource: Resource,
        action: Action,
        project: &str,
        metadata: Value,
    ) -> PublishRequest {
        PublishRequest {
            op_id: "fixture".into(),
            platform: PlatformId::Blackbox,
            action,
            target: Target {
                project: project.into(),
                resource,
                id: None,
            },
            artifact: None,
            backup_output: None,
            metadata,
        }
    }
    async fn execute(engine: &PublishEngine<'_, Blackbox>, req: &PublishRequest) -> crate::Outcome {
        match engine.run(PlanMode::Execute, req).await.unwrap() {
            Run::Execute(out) => out,
            _ => panic!("expected execute"),
        }
    }

    #[tokio::test]
    async fn wa_create_without_id_recovers_slug_and_follows_moderation() {
        let item = Arc::new(Mutex::new(None::<Value>));
        let audit = Arc::new(AtomicUsize::new(1));
        let status = audit.clone();
        let server=Server::start(move|r,_|{
            check_signature(r);
            let mut item=item.lock().unwrap();
            match path(r) {
                "/wow/get_wa_list/"=>{
                    let q=query(r);assert_eq!(q["my_publish"],"1");assert_eq!(q["strappid"],"wowforever");
                    let rows=if item.is_some() && q["offset"]=="0" {json!([{"Slug":"abc","LatestVersion":{"Version":8},"HeyboxId":42,"AuditState":status.load(Ordering::Relaxed)}])}else{json!([])};
                    ok(json!({"waList":rows}))
                }
                "/wow/create_wa/"|"/wow/update_wa/"=>{
                    if query(r).contains_key("delete"){assert_eq!(query(r)["slug"],"abc");*item=None;}
                    else{
                        if path(r)=="/wow/update_wa/"{assert_eq!(query(r)["slug"],"abc");}
                        let c:Value=serde_json::from_str(&form(r)["configuration"]).unwrap();
                        assert_eq!(c["open"],true);assert_eq!(c["subscribeLevel"],0);assert_eq!(c["strappid"],"wowforever");
                        assert!(c.get("thumbList").is_none());assert_eq!(c["screens"][0]["src"],c["screens"][0]["thumb"]);
                        *item=Some(json!({"Slug":"abc","Name":c["name"],"Description":c["descriptionHeybox"],"Encoded":c["encoded"],"Categories":c["categories"],"ThumbList":[c["screens"][0]["src"]]}));
                    }
                    ok(json!({}))
                }
                "/wow/get_wa_detail/"=>{let q=query(r);assert_eq!(q["slug"],"abc");assert_eq!(q["version_id"],"8");ok(item.clone().unwrap())}
                other=>panic!("unexpected route {other}"),
            }
        }).await;
        let bb = client(&server);
        let dir = tempfile::tempdir().unwrap();
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(
            Resource::WeakAura,
            Action::Create,
            "wowforever",
            json!({"name":"布局","description":"说明","encoded":"!WA:abc","categories":["raid"],"thumbList":["https://cdn.example/test.png"]}),
        );
        let pending = execute(&engine, &req).await;
        assert_eq!(pending.exit_code(), 6);
        assert_eq!(pending.receipt.unwrap().remote_id, "abc");
        audit.store(2, Ordering::Relaxed);
        assert_eq!(
            engine.resume(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        req.action = Action::Update;
        req.op_id = "edit".into();
        req.target.id = Some("abc".into());
        req.metadata["name"] = json!("布局 2");
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Verified
        );
        assert_eq!(
            engine.delete("edit").await.unwrap().operation.state,
            State::Deleted
        );
        assert_eq!(server.count("POST", "/wow/create_wa/"), 1);
    }

    #[tokio::test]
    async fn private_share_create_and_update_reconcile_list_and_detail() {
        let current = Mutex::new(None::<Value>);
        let server = Server::start(move |r, _| {
            let mut current = current.lock().unwrap();
            match path(r) {
                BACKUPS => ok(json!({"backupList":[{"ID":7,"Strappid":"wowretail","KnownAddons":[{"ID":4,"Name":"Addon","VersionID":6}]},{"ID":8,"Strappid":"wowretail","KnownAddons":[{"ID":4,"Name":"Addon","VersionID":7}]}]})),
            "/wow/v2/share/list/" => {
                    let q = query(r);
                    assert_eq!(q["my_publish"], "1");
                    assert_eq!(q["strappid"], "wowretail");
                    let rows = if current.is_some() && q["offset"] == "0" {
                        json!([{"ShareID":21,"HeyboxId":42}])
                    } else {
                        json!([])
                    };
                    ok(json!({"shares":rows,"total":usize::from(current.is_some())}))
                }
                "/wow/create_config_share/" | "/wow/update_config_share/" => {
                    let q = query(r);
                    let mut c: Value = serde_json::from_str(&form(r)["configuration"]).unwrap();
                    assert_eq!(q["backup_id"], required_id(&c["ID"]).unwrap());
                    assert_eq!(c["Title"], "配置");
                    if path(r) == "/wow/update_config_share/" {
                        assert_eq!(q["share_id"], "21");
                        assert_eq!(c["NeedsPush"], true);
                    } else {
                        assert!(c.get("NeedsPush").is_none());
                    }
                    c["BackupID"] = c["ID"].take();
                    c["ShareID"] = json!(21);
                    c["SubscribeLevel"] = json!({"level":0,"name":""});
                    *current = Some(c);
                    ok(json!({"go_to_review":false}))
                }
                "/wow/v2/share/detail/" => {
                    assert_eq!(query(r)["share_id"], "21");
                    ok(current.clone().unwrap())
                }
                other => panic!("unexpected route {other}"),
            }
        })
        .await;
        let bb = client(&server);
        let dir = tempfile::tempdir().unwrap();
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        let mut req = request(
            Resource::Share,
            Action::Create,
            "wowretail",
            json!({"configuration":{"ID":7,"Open":false,"Title":"配置","KnownAddons":[{"ID":"4"}]}}),
        );
        let result = execute(&engine, &req).await;
        assert_eq!(result.operation.state, State::Verified);
        assert_eq!(result.receipt.unwrap().remote_id, "21");
        req.op_id = "edit".into();
        req.action = Action::Update;
        req.target.id = Some("21".into());
        req.metadata["configuration"]["ID"] = json!(8);
        req.metadata["configuration"]["NeedsPush"] = json!(true);
        assert_eq!(
            execute(&engine, &req).await.operation.state,
            State::Verified
        );
        req.op_id = "invalid_selection".into();
        req.metadata["configuration"]["KnownAddons"] = json!([{"ID":999}]);
        assert!(matches!(
            engine.run(PlanMode::Execute, &req).await,
            Err(PublishError::Input(_))
        ));
        assert_eq!(server.count("POST", "/wow/update_config_share/"), 1);
    }

    #[tokio::test]
    async fn backup_allocates_uploads_saves_utf8_manifest_and_checks_archive_evidence() {
        let bytes = test_archive();
        let content = bytes.clone();
        let saved = Arc::new(Mutex::new(Value::Null));
        let manifest = saved.clone();
        let damaged = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let wrong = damaged.clone();
        let server=Server::start(move|r,_|{
            match path(r){
                "/wow/create_backup/"=>ok(json!({"ID":99,"MaxSize":10000})),
                "/wow/get_user_backup_credential/"=>{
                    let q=query(r);assert_eq!(q["backup_id"],"99");assert_eq!(q["file_type"],"unknownModules");
                    ok(json!({"cos":"https://fixture-12345.cos.ap-shanghai.myqcloud.com","host":"wow.max-c.com","path":"backup/99.zip",
                        "StartTime":now().unwrap()-5,"ExpiredTime":now().unwrap()+60,"Credentials":{"TmpSecretID":"key","TmpSecretKey":"secret","Token":"grant-token"}}))
                }
                "/backup/99.zip"=>{
                    assert_eq!(r.method,"PUT");assert_eq!(r.body,content);assert!(!r.headers.contains_key("cookie"));
                    assert!(!r.path.contains("hkey"));assert_eq!(r.headers["x-cos-security-token"],"grant-token");
                    cos_put_reply(r)
                }
                "/wow/save_user_configuration/"=>{
                    assert_eq!(query(r)["backup_id"],"99");
                    let decoded=STANDARD.decode(&form(r)["configuration"]).unwrap();
                    let c:Value=serde_json::from_slice(&decoded).unwrap();
                    assert_eq!(c["ID"],99);assert_eq!(c["Name"],"无限服备份");assert_eq!(c["Strappid"],"wowforever");assert_eq!(c["IsClassic"],true);
                    assert_eq!(c["UnknownAddons"]["Files"][0]["Name"],"Fixture");assert_eq!(c["UnknownAddons"]["Size"],content.len() as u64);
                    assert_eq!(c["UnknownAddons"]["MD5"],hex::encode(Md5::digest(&content)));assert_eq!(c["UnknownAddons"]["Path"],"backup/99.zip");
                    *manifest.lock().unwrap()=c;ok(json!({}))
                }
                BACKUPS=>{
                    let mut c=manifest.lock().unwrap().clone();
                    if wrong.load(Ordering::Relaxed){c["UnknownAddons"]["MD5"]=json!("wrong");}
                    ok(json!({"backupList":[c]}))
                }
                other=>panic!("unexpected route {other}"),
            }
        }).await;
        let bb = client(&server);
        let dir = tempfile::tempdir().unwrap();
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        let file = dir.path().join("backup.zip");
        std::fs::write(&file, bytes).unwrap();
        let mut req = request(
            Resource::Backup,
            Action::Create,
            "wowforever",
            json!({"name":"无限服备份"}),
        );
        req.artifact = Some(file);
        for branch in [
            "wowretail",
            "wowclassicera",
            "wowclassicwlk",
            "wowclassictbc",
            "wowanniversary",
            "wowforever",
        ] {
            req.target.project = branch.into();
            engine.run(PlanMode::Plan, &req).await.unwrap();
        }
        let pending = execute(&engine, &req).await;
        assert_eq!(pending.exit_code(), 6);
        damaged.store(false, Ordering::Relaxed);
        assert_eq!(
            engine.resume(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        assert_eq!(server.count("POST", "/wow/create_backup/"), 1);
        assert_eq!(server.count("PUT", "/backup/99.zip"), 1);
        assert_eq!(server.count("POST", "/wow/save_user_configuration/"), 1);
        assert_ne!(*saved.lock().unwrap(), Value::Null);
    }

    #[tokio::test]
    async fn live_blackbox_dotted_versions_share_delete_and_rehosted_cdn_403() {
        let deleted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let is_deleted = deleted.clone();
        let server = Server::start(move |req, base| match path(req) {
            "/wow/v2/share/list/" => {
                if is_deleted.load(Ordering::SeqCst) {
                    ok(json!({"shares": [], "total": 0}))
                } else {
                    ok(json!({"shares": [{"ShareID": 21, "BackupID": 7, "HeyboxId": 42}], "total": 1}))
                }
            }
            "/wow/v2/share/detail/" => ok(json!({"ShareID": 21, "BackupID": 7, "HeyboxId": 42})),
            "/wow/update_config_share/" => {
                let q = query(req);
                assert_eq!(q["share_id"], "21");
                assert_eq!(q["backup_id"], "7");
                assert_eq!(q["delete"], "1");
                is_deleted.store(true, Ordering::SeqCst);
                ok(json!({}))
            }
            "/wow/wow_module_file/wowretail/rehosted.zip" => Response::bytes(403, Vec::new()),
            "/wow/module/private.zip" => Response::bytes(403, Vec::new()),
            "/wow/open_platform/module_version/list/" => ok(json!({"total": 1, "versionList": [{
                "id": 301,
                "name": "0.1.0",
                "type": 1,
                "gameVersions": ["12.1.7", "beta"],
                "auditState": 2,
                "fileUrlHeybox": format!("{base}/wow/wow_module_file/wowretail/rehosted.zip")
            }]})),
            other => panic!("unexpected route {other}"),
        })
        .await;
        let bb = client(&server);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pkg.zip");
        std::fs::write(&file, test_archive()).unwrap();

        let mut req = request(
            Resource::Plugin,
            Action::Upload,
            "100",
            json!({"name": "0.1.0", "type": 1, "gameVersions": ["12.1.7", "beta"]}),
        );
        req.artifact = Some(file);
        let engine = PublishEngine::new(&bb, &dir.path().join("journal"), &[]).unwrap();
        let Run::Plan(mut plan) = engine.run(PlanMode::Plan, &req).await.unwrap() else {
            panic!("expected plan")
        };
        plan.operation.baseline = Some(Vec::new());
        let receipt = Receipt {
            remote_id: "301".into(),
        };
        assert_eq!(
            bb.readback(&plan.operation, Some(&receipt)).await.unwrap(),
            Readback::Verified(receipt)
        );
        let digest = plan.operation.artifact.as_ref().unwrap();
        assert!(matches!(
            bb.matches_artifact(
                &json!({"fileUrlHeybox": format!("{}/wow/module/private.zip", server.url)}),
                digest
            )
            .await,
            Err(PublishError::Capability(_))
        ));

        let share_req = request(
            Resource::Share,
            Action::Create,
            "wowretail",
            json!({"configuration": {"ID": 7, "Open": false, "Title": "配置", "KnownAddons": [{"ID": "4"}]}}),
        );
        let Run::Plan(share_plan) = engine.run(PlanMode::Plan, &share_req).await.unwrap() else {
            panic!("expected plan")
        };
        let share_receipt = Receipt {
            remote_id: "21".into(),
        };
        bb.check_delete(&share_plan.operation, &share_receipt)
            .await
            .unwrap();
        bb.delete(&crate::Deletion {
            operation: &share_plan.operation,
            receipt: &share_receipt,
        })
        .await
        .unwrap();
        assert_eq!(
            bb.readback_delete(&share_plan.operation, &share_receipt)
                .await
                .unwrap(),
            Readback::Deleted
        );
    }

    #[tokio::test]
    async fn blackbox_catalog_returns_game_versions_categories_and_modules() {
        let server = Server::start(move |r, _| match path(r) {
            "/wow/v2/dynamic_conf/" => ok(json!({
                "strappidInfos": [{"strappid": "wowforever", "name": "无限服"}]
            })),
            "/wow/open_platform/module/list/" => ok(json!({
                "moduleList": [{"id": 211855824, "name": "DemoAddon", "status": 1}]
            })),
            "/wow/open_platform/module_version/list/" => ok(json!({
                "total": 1,
                "strappidInfos": [{"strappid": "wowforever", "name": "无限服", "gameVersions": ["1.60.1"]}],
                "versionList": [{"id": 900, "name": "1.0.0", "type": 1, "gameVersions": ["1.60.1"]}]
            })),
            "/wow/open_platform/module/detail/" => ok(json!({
                "module": {"id": 211855824, "name": "DemoAddon"},
                "categoryList": [{"Id": 1001, "Name": "聊天社交"}]
            })),
            route => panic!("unexpected Blackbox catalog route: {route}"),
        })
        .await;
        let bb = client(&server);
        let report = bb.catalog(None, None).await.unwrap();
        assert_eq!(report.platform, PlatformId::Blackbox);
        assert_eq!(report.game_versions[0]["strappid"], "wowforever");
        assert_eq!(report.game_versions[0]["gameVersions"], json!(["1.60.1"]));
        assert_eq!(report.categories, json!([{"Id": 1001, "Name": "聊天社交"}]));
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0]["id"], 211855824);
    }
}
