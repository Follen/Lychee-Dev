//! Publishing sessions bound to one platform, account and Windows user.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::platform::valid_id;
use crate::{PlatformId, PublishError};

/// Result of polling the platform for a single QR login attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum QrPollState {
    Waiting,
    Scanned,
    Confirmed,
    ChallengeRequired { kind: String, detail: String },
    Expired { reason: String },
    Cancelled,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub expires: Option<i64>,
}

impl fmt::Debug for SessionCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCookie")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

/// NetEase URS session cookie name issued for DD login.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum DdSessionCookieName {
    #[default]
    #[serde(rename = "NTES_YD_SESS")]
    NtesYdSess,
    #[serde(rename = "NTES_SESS")]
    NtesSess,
}

impl DdSessionCookieName {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NtesYdSess => "NTES_YD_SESS",
            Self::NtesSess => "NTES_SESS",
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "NTES_YD_SESS" => Some(Self::NtesYdSess),
            "NTES_SESS" => Some(Self::NtesSess),
            _ => None,
        }
    }
}

/// Credential payload serialized only for encrypted persistence.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "platform", rename_all = "snake_case")]
pub enum StoredSession {
    Dd {
        uid: String,
        ntes_yd_sess: String,
        #[serde(default)]
        cookie_name: DdSessionCookieName,
        token: Option<String>,
        token_updated_at: Option<u64>,
        dd_root: Option<PathBuf>,
    },
    Blackbox {
        heybox_id: String,
        pkey: String,
        device_id: String,
        web_version: String,
        expire_at: Option<u64>,
        cookies: Vec<SessionCookie>,
    },
    Modus {
        user_id: String,
        token: String,
        device_id: Option<String>,
        expire_at: Option<u64>,
        author_name: Option<String>,
    },
}

impl fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredSession")
            .field("platform", &self.platform())
            .field("account", &self.account_id())
            .finish_non_exhaustive()
    }
}

impl StoredSession {
    pub fn platform(&self) -> PlatformId {
        match self {
            Self::Dd { .. } => PlatformId::Dd,
            Self::Blackbox { .. } => PlatformId::Blackbox,
            Self::Modus { .. } => PlatformId::Modus,
        }
    }

    pub fn account_id(&self) -> &str {
        match self {
            Self::Dd { uid, .. } => uid,
            Self::Blackbox { heybox_id, .. } => heybox_id,
            Self::Modus { user_id, .. } => user_id,
        }
    }
}

/// Local session availability and expiry, safe to expose in CLI output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionStatus {
    pub platform: PlatformId,
    pub account: String,
    pub authenticated: bool,
    pub expires_at: Option<u64>,
    pub detail: Option<String>,
}

/// Local publishing accounts and the number of encrypted slots without a valid index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionList {
    pub sessions: Vec<SessionStatus>,
    pub unindexed_count: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionMeta {
    platform: PlatformId,
    account: String,
}

/// Protects session bytes and authenticates their platform/account binding.
pub trait SessionCipher: Send + Sync {
    fn encrypt(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError>;
    fn decrypt(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError>;
}

/// Persists one encrypted record per case-sensitive account and platform.
pub struct SessionStore {
    root: PathBuf,
    cipher: Box<dyn SessionCipher>,
}

impl SessionStore {
    pub fn new(publish_dir: impl AsRef<Path>) -> Self {
        Self::with_cipher(publish_dir, Dpapi)
    }

    pub fn with_cipher(
        publish_dir: impl AsRef<Path>,
        cipher: impl SessionCipher + 'static,
    ) -> Self {
        Self {
            root: publish_dir.as_ref().join("sessions"),
            cipher: Box::new(cipher),
        }
    }

    fn path(&self, platform: PlatformId, account: &str) -> Result<PathBuf, PublishError> {
        if !valid_id(account) {
            return Err(PublishError::Input(
                "invalid publishing account identity".into(),
            ));
        }
        let hash = blake3::hash(account.as_bytes()).to_hex();
        Ok(self
            .root
            .join(platform.as_str())
            .join(format!("{hash}.session")))
    }

    pub fn load(
        &self,
        platform: PlatformId,
        account: &str,
    ) -> Result<Option<StoredSession>, PublishError> {
        let encrypted = match fs::read(self.path(platform, account)?) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(session_io(error)),
        };
        let plaintext = self
            .cipher
            .decrypt(&encrypted, entropy(platform, account).as_bytes())?;
        let session: StoredSession =
            serde_json::from_slice(&plaintext).map_err(|_| invalid_record())?;
        if session.platform() != platform || session.account_id() != account {
            return Err(identity_mismatch());
        }
        Ok(Some(session))
    }

    pub fn save(&self, account: &str, session: &StoredSession) -> Result<(), PublishError> {
        let platform = session.platform();
        let path = self.path(platform, account)?;
        if session.account_id() != account {
            return Err(identity_mismatch());
        }
        let _lock = self.slot_lock(platform, &path)?;
        self.replace(&path, account, session)
    }

    /// Write or repair the account index sidecar for an existing verified session slot.
    pub fn ensure_index(&self, platform: PlatformId, account: &str) -> Result<bool, PublishError> {
        let path = self.path(platform, account)?;
        let _lock = self.slot_lock(platform, &path)?;
        if self.load(platform, account)?.is_none() {
            return Ok(false);
        }
        let meta_path = path.with_extension("meta.json");
        let expected = SessionMeta {
            platform,
            account: account.to_owned(),
        };
        let already_valid = fs::read(&meta_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SessionMeta>(&bytes).ok())
            .is_some_and(|m| m.platform == expected.platform && m.account == expected.account);
        if already_valid {
            return Ok(false);
        }
        let directory = self.root.join(platform.as_str());
        fs::create_dir_all(&directory).map_err(session_io)?;
        let metadata = serde_json::to_vec(&expected).map_err(|_| invalid_record())?;
        atomic_replace(&directory, &meta_path, &metadata)?;
        Ok(true)
    }

    /// Discover indexed accounts without changing the store or contacting any platform.
    pub fn list(&self, platform: Option<PlatformId>) -> Result<SessionList, PublishError> {
        let mut list = SessionList {
            sessions: Vec::new(),
            unindexed_count: 0,
        };
        let platforms = [PlatformId::Dd, PlatformId::Blackbox, PlatformId::Modus];
        for &platform in platform
            .as_ref()
            .map_or(platforms.as_slice(), std::slice::from_ref)
        {
            let entries = match fs::read_dir(self.root.join(platform.as_str())) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(session_io(error)),
            };
            for entry in entries {
                let entry = entry.map_err(session_io)?;
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "session")
                    || !entry.file_type().map_err(session_io)?.is_file()
                {
                    continue;
                }
                let meta = match fs::read(path.with_extension("meta.json")) {
                    Ok(bytes) => serde_json::from_slice::<SessionMeta>(&bytes).ok(),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => return Err(session_io(error)),
                };
                let Some(meta) = meta.filter(|m| {
                    m.platform == platform
                        && valid_id(&m.account)
                        && path.file_stem().and_then(|s| s.to_str())
                            == Some(blake3::hash(m.account.as_bytes()).to_hex().as_str())
                }) else {
                    list.unindexed_count += 1;
                    continue;
                };
                list.sessions
                    .push(match self.status(platform, &meta.account) {
                        Ok(status) => status,
                        Err(PublishError::Protocol(_)) => SessionStatus {
                            platform,
                            account: meta.account,
                            authenticated: false,
                            expires_at: None,
                            detail: Some("stored session is unreadable".into()),
                        },
                        Err(error) => return Err(error),
                    });
            }
        }
        list.sessions.sort_by(|a, b| {
            (a.platform.as_str(), &a.account).cmp(&(b.platform.as_str(), &b.account))
        });
        Ok(list)
    }

    fn slot_lock(&self, platform: PlatformId, path: &Path) -> Result<fs::File, PublishError> {
        // Keep the lock inode stable across logout and atomic session replacement.
        let dir = self.root.join("locks").join(platform.as_str());
        fs::create_dir_all(&dir).map_err(session_io)?;
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(
                dir.join(path.file_name().ok_or_else(invalid_record)?)
                    .with_extension("lock"),
            )
            .map_err(session_io)?;
        lock.lock().map_err(session_io)?;
        Ok(lock)
    }

    fn replace(
        &self,
        path: &Path,
        account: &str,
        session: &StoredSession,
    ) -> Result<(), PublishError> {
        let platform = session.platform();
        let plaintext = serde_json::to_vec(session).map_err(|_| invalid_record())?;
        let encrypted = self
            .cipher
            .encrypt(&plaintext, entropy(platform, account).as_bytes())?;
        let directory = self.root.join(platform.as_str());
        fs::create_dir_all(&directory).map_err(session_io)?;
        let meta = SessionMeta {
            platform,
            account: account.to_owned(),
        };
        let metadata = serde_json::to_vec(&meta).map_err(|_| invalid_record())?;
        // Readers enumerate ciphertext. Publish its index before making a new slot visible.
        atomic_replace(&directory, &path.with_extension("meta.json"), &metadata)?;
        atomic_replace(&directory, path, &encrypted)
    }

    /// Replace credentials for the same platform and account after renewal.
    pub fn renew(
        &self,
        account: &str,
        existing: &StoredSession,
        updated: &StoredSession,
    ) -> Result<(), PublishError> {
        if existing.platform() != updated.platform()
            || existing.account_id() != updated.account_id()
        {
            return Err(identity_mismatch());
        }
        if existing.account_id() != account {
            return Err(identity_mismatch());
        }
        let platform = existing.platform();
        let path = self.path(platform, account)?;
        let _lock = self.slot_lock(platform, &path)?;
        match self.load(platform, account) {
            Ok(Some(current)) if &current == existing => self.replace(&path, account, updated),
            Ok(_) | Err(PublishError::Protocol(_)) => Err(PublishError::Capability(
                "stored publishing session was removed or changed during renewal".into(),
            )),
            Err(err) => Err(err),
        }
    }

    pub fn delete(&self, platform: PlatformId, account: &str) -> Result<(), PublishError> {
        let path = self.path(platform, account)?;
        let meta = path.with_extension("meta.json");
        if !path.try_exists().map_err(session_io)? && !meta.try_exists().map_err(session_io)? {
            return Ok(());
        }
        let _lock = self.slot_lock(platform, &path)?;
        for file in [path, meta] {
            match fs::remove_file(file) {
                Ok(()) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(session_io(error)),
            }
        }
        Ok(())
    }

    /// Inspect local credentials and their recorded expiry without contacting the platform.
    pub fn status(
        &self,
        platform: PlatformId,
        account: &str,
    ) -> Result<SessionStatus, PublishError> {
        let session = self.load(platform, account)?;
        let (present, expires_at) = match &session {
            Some(StoredSession::Dd { ntes_yd_sess, .. }) => (!ntes_yd_sess.trim().is_empty(), None),
            Some(StoredSession::Blackbox {
                pkey, expire_at, ..
            }) => (!pkey.trim().is_empty(), *expire_at),
            Some(StoredSession::Modus {
                token, expire_at, ..
            }) => (!token.trim().is_empty(), *expire_at),
            None => (false, None),
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| PublishError::Capability("invalid session clock".into()))?
            .as_secs();
        let detail = if session.is_none() {
            Some("no stored session")
        } else if expires_at.is_some_and(|end| end <= now) {
            Some("stored session expired")
        } else if !present {
            Some("stored credential is empty")
        } else {
            None
        };
        Ok(SessionStatus {
            platform,
            account: account.into(),
            authenticated: detail.is_none(),
            expires_at,
            detail: detail.map(str::to_owned),
        })
    }
}

fn atomic_replace(directory: &Path, path: &Path, bytes: &[u8]) -> Result<(), PublishError> {
    let (stage, mut file) = crate::journal::stage_file(directory).map_err(session_io)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(windows)]
        {
            use windows_sys::Win32::Storage::FileSystem::{
                MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
            };
            crate::journal::move_file(
                &stage,
                path,
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )?;
        }
        #[cfg(not(windows))]
        fs::rename(&stage, path)?;
        #[cfg(unix)]
        fs::File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&stage);
    }
    result.map_err(session_io)
}

fn entropy(platform: PlatformId, account: &str) -> String {
    format!("lycheedev.publish.session.v1:{platform}:{account}")
}

fn invalid_record() -> PublishError {
    PublishError::Protocol("invalid encrypted publishing session".into())
}

fn identity_mismatch() -> PublishError {
    PublishError::Protocol("publishing session identity mismatch".into())
}

fn session_io(error: io::Error) -> PublishError {
    PublishError::Journal(format!("publishing session I/O failed ({})", error.kind()))
}

struct Dpapi;

enum CipherOperation {
    Protect,
    Unprotect,
}

impl SessionCipher for Dpapi {
    fn encrypt(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError> {
        dpapi(CipherOperation::Protect, plaintext, entropy)
    }
    fn decrypt(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError> {
        dpapi(CipherOperation::Unprotect, ciphertext, entropy)
    }
}

#[cfg(not(windows))]
fn dpapi(_: CipherOperation, _: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
    Err(PublishError::Capability(
        "DPAPI session storage is only available on Windows".into(),
    ))
}

#[cfg(windows)]
fn dpapi(
    operation: CipherOperation,
    input: &[u8],
    entropy: &[u8],
) -> Result<Vec<u8>, PublishError> {
    use std::ptr;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    let blob = |bytes: &[u8]| -> Result<CRYPT_INTEGER_BLOB, PublishError> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).map_err(|_| invalid_record())?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    };
    let input = blob(input)?;
    let entropy = blob(entropy)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI only reads the two live input slices. It initializes output on success.
    let ok = unsafe {
        match operation {
            CipherOperation::Protect => CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
            CipherOperation::Unprotect => CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
        }
    };
    if ok == 0 {
        return Err(match operation {
            CipherOperation::Protect => {
                PublishError::Capability("cannot encrypt publishing session with DPAPI".into())
            }
            CipherOperation::Unprotect => invalid_record(),
        });
    }
    if output.pbData.is_null() {
        return Err(invalid_record());
    }
    // SAFETY: On success DPAPI returns cbData initialized bytes in one LocalAlloc allocation.
    // Copy them before releasing that allocation exactly once.
    unsafe {
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A deterministic codec for exercising the store on any test host.
    struct FixtureCipher;
    impl SessionCipher for FixtureCipher {
        fn encrypt(&self, plaintext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError> {
            Ok([blake3::hash(entropy).as_bytes().as_slice(), plaintext].concat())
        }

        fn decrypt(&self, ciphertext: &[u8], entropy: &[u8]) -> Result<Vec<u8>, PublishError> {
            ciphertext
                .strip_prefix(blake3::hash(entropy).as_bytes().as_slice())
                .map(<[u8]>::to_vec)
                .ok_or_else(invalid_record)
        }
    }

    fn modus(account: &str, token: &str) -> StoredSession {
        StoredSession::Modus {
            user_id: account.into(),
            token: token.into(),
            device_id: Some("private-device".into()),
            expire_at: None,
            author_name: Some("private-author".into()),
        }
    }

    fn cookie() -> SessionCookie {
        SessionCookie {
            name: "sid".into(),
            value: "private-cookie".into(),
            domain: "example.test".into(),
            path: "/".into(),
            secure: true,
            expires: Some(12345),
        }
    }

    fn sessions() -> [StoredSession; 3] {
        [
            StoredSession::Dd {
                uid: "Author".into(),
                ntes_yd_sess: "private-session".into(),
                cookie_name: DdSessionCookieName::NtesYdSess,
                token: Some("private-token".into()),
                token_updated_at: Some(12345),
                dd_root: Some("private-path".into()),
            },
            StoredSession::Blackbox {
                heybox_id: "Author".into(),
                pkey: "private-pkey".into(),
                device_id: "private-device".into(),
                web_version: "1".into(),
                expire_at: None,
                cookies: vec![cookie()],
            },
            modus("Author", "private-token"),
        ]
    }

    #[test]
    fn debug_and_status_only_expose_public_identity_and_availability() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_cipher(dir.path(), FixtureCipher);
        assert!(!format!("{:?}", cookie()).contains("private-"));
        for session in sessions() {
            assert!(!format!("{session:?}").contains("private-"));
            let platform = session.platform();
            assert!(!store.status(platform, "Author").unwrap().authenticated);
            store.save("Author", &session).unwrap();
            assert_eq!(store.load(platform, "Author").unwrap(), Some(session));
            let status = store.status(platform, "Author").unwrap();
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::json!({
                    "account": "Author", "platform": platform, "authenticated": true, "expires_at": null, "detail": null
                })
            );
        }
        let mut expired = modus("Author", "private-token");
        if let StoredSession::Modus { expire_at, .. } = &mut expired {
            *expire_at = Some(1);
        }
        store.save("Author", &expired).unwrap();
        let status = store.status(PlatformId::Modus, "Author").unwrap();
        assert!(!status.authenticated);
        assert_eq!(status.expires_at, Some(1));
    }

    #[test]
    fn discover_sorted_local_sessions_without_writing_or_exposing_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("publish");
        let store = SessionStore::with_cipher(&root, FixtureCipher);
        assert_eq!(
            store.list(None).unwrap(),
            SessionList {
                sessions: vec![],
                unindexed_count: 0
            }
        );
        assert!(!root.exists());
        for session in sessions()
            .into_iter()
            .chain([modus("Alice", "private-token")])
        {
            let account = session.account_id();
            let platform = session.platform();
            store.save(account, &session).unwrap();
            let path = store
                .path(platform, account)
                .unwrap()
                .with_extension("meta.json");
            let bytes = fs::read(path).unwrap();
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                serde_json::json!({"platform":platform, "account":account})
            );
        }
        let slot = store.path(PlatformId::Modus, "Author").unwrap();
        fs::write(&slot, b"private-corruption").unwrap();
        let list = store.list(None).unwrap();
        assert!(!format!("{list:?}").contains("private-"));
        assert!(!serde_json::to_string(&list).unwrap().contains("private-"));
        assert_eq!(list.unindexed_count, 0);
        assert_eq!(
            list.sessions
                .iter()
                .map(|s| (s.platform, s.account.as_str(), s.authenticated))
                .collect::<Vec<_>>(),
            [
                (PlatformId::Blackbox, "Author", true),
                (PlatformId::Dd, "Author", true),
                (PlatformId::Modus, "Alice", true),
                (PlatformId::Modus, "Author", false)
            ]
        );
        assert_eq!(
            list.sessions[3].detail.as_deref(),
            Some("stored session is unreadable")
        );

        let meta = slot.with_extension("meta.json");
        let original = fs::read(&meta).unwrap();
        for bad in [
            None,
            Some("private-garbage"),
            Some(r#"{"platform":"dd","account":"Author"}"#),
            Some(r#"{"platform":"modus","account":"Alice"}"#),
            Some(r#"{"platform":"modus","account":"../invalid"}"#),
            Some(r#"{"platform":"modus","account":"Author","token":"private-token"}"#),
        ] {
            if let Some(bad) = bad {
                fs::write(&meta, bad).unwrap()
            } else {
                fs::remove_file(&meta).unwrap()
            }
            let list = store.list(Some(PlatformId::Modus)).unwrap();
            assert_eq!(list.unindexed_count, 1);
            assert_eq!(
                list.sessions,
                [store.status(PlatformId::Modus, "Alice").unwrap()]
            );
        }
        fs::write(&meta, original).unwrap();
        store.delete(PlatformId::Modus, "Author").unwrap();
        assert!(!meta.exists() && !slot.exists());
    }

    #[test]
    fn save_and_renew_reject_cross_account_and_cross_platform_binding() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_cipher(dir.path(), FixtureCipher);
        let [dd, _, original] = sessions();
        let other = modus("author", "private-other");
        assert!(matches!(
            store.save("../Author", &original),
            Err(PublishError::Input(_))
        ));
        assert!(matches!(
            store.save("author", &original),
            Err(PublishError::Protocol(_))
        ));
        assert!(!dir.path().join("sessions").exists());
        store.save("Author", &original).unwrap();
        store.save("author", &other).unwrap();
        assert!(matches!(
            store.renew("Author", &original, &other),
            Err(PublishError::Protocol(_))
        ));
        assert!(matches!(
            store.renew("Author", &original, &dd),
            Err(PublishError::Protocol(_))
        ));
        assert!(matches!(
            store.renew("author", &original, &original),
            Err(PublishError::Protocol(_))
        ));
        assert_eq!(
            store.load(PlatformId::Modus, "Author").unwrap(),
            Some(original)
        );
        assert_eq!(
            store.load(PlatformId::Modus, "author").unwrap(),
            Some(other)
        );
        assert!(store.load(PlatformId::Dd, "Author").unwrap().is_none());
    }

    #[test]
    fn load_rejects_corrupt_ciphertext_malformed_plaintext_and_wrong_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_cipher(dir.path(), FixtureCipher);
        let platform = PlatformId::Modus;
        let [dd, _, session] = sessions();
        store.save("Author", &session).unwrap();
        let path = store.path(platform, "Author").unwrap();
        let entropy = entropy(platform, "Author");
        for bytes in [
            b"corrupt-private-data".to_vec(),
            FixtureCipher
                .encrypt(b"private-invalid-json", entropy.as_bytes())
                .unwrap(),
            FixtureCipher
                .encrypt(&serde_json::to_vec(&dd).unwrap(), entropy.as_bytes())
                .unwrap(),
            FixtureCipher
                .encrypt(
                    &serde_json::to_vec(&modus("author", "private-token")).unwrap(),
                    entropy.as_bytes(),
                )
                .unwrap(),
        ] {
            fs::write(&path, bytes).unwrap();
            let err = store.load(platform, "Author").unwrap_err();
            assert!(matches!(err, PublishError::Protocol(_)));
            assert!(!err.to_string().contains("private-"));
        }
    }

    #[test]
    fn delayed_renewal_cannot_overwrite_a_new_login_or_restore_logout() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::with_cipher(dir.path(), FixtureCipher);
        let session = modus("42", "original");
        let replacement = modus("42", "new login");
        let stale = modus("42", "renewal of original");
        store.save("42", &session).unwrap();
        store.save("42", &replacement).unwrap();
        let changed = Err(PublishError::Capability(
            "stored publishing session was removed or changed during renewal".into(),
        ));
        assert_eq!(store.renew("42", &session, &stale), changed);
        assert_eq!(
            store.load(PlatformId::Modus, "42").unwrap(),
            Some(replacement)
        );
        store.delete(PlatformId::Modus, "42").unwrap();
        assert_eq!(store.renew("42", &session, &stale), changed);
        assert_eq!(store.load(PlatformId::Modus, "42").unwrap(), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_dpapi_encrypts_binds_and_atomically_replaces_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let account = "Author";
        for session in sessions() {
            let platform = session.platform();
            let path = dir
                .path()
                .join("sessions")
                .join(platform.as_str())
                .join(format!(
                    "{}.session",
                    blake3::hash(account.as_bytes()).to_hex()
                ));
            store.save(account, &session).unwrap();
            let bytes = fs::read(&path).unwrap();
            assert!(
                !bytes
                    .windows(b"private-".len())
                    .any(|part| part == b"private-")
            );
            assert!(
                Dpapi
                    .decrypt(&bytes, entropy(platform, "author").as_bytes())
                    .is_err()
            );
            fs::write(store.path(platform, "author").unwrap(), &bytes).unwrap();
            assert!(matches!(
                store.load(platform, "author"),
                Err(PublishError::Protocol(_))
            ));
            store.delete(platform, "author").unwrap();
            assert_eq!(
                store.load(platform, account).unwrap().as_ref(),
                Some(&session)
            );
            if platform == PlatformId::Modus {
                use std::os::windows::fs::OpenOptionsExt;
                use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
                let reader = fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ)
                    .open(&path)
                    .unwrap();
                let renewed = modus(account, "private-renewed");
                assert!(matches!(
                    store.renew(account, &session, &renewed),
                    Err(PublishError::Journal(_))
                ));
                drop(reader);
                assert_eq!(bytes, fs::read(&path).unwrap());
                assert_eq!(
                    store.load(platform, account).unwrap().as_ref(),
                    Some(&session)
                );
                store.renew(account, &session, &renewed).unwrap();
                assert_ne!(fs::read(&path).unwrap(), bytes);
                assert_eq!(store.load(platform, account).unwrap(), Some(renewed));
            }
            store.delete(platform, account).unwrap();
            assert!(store.load(platform, account).unwrap().is_none());
            assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
        }
    }

    #[test]
    fn legacy_dd_session_json_defaults_to_ntes_yd_sess() {
        let legacy = serde_json::json!({
            "platform": "dd",
            "uid": "123",
            "ntes_yd_sess": "legacy-cookie",
            "token": "legacy-token",
            "token_updated_at": 12345,
            "dd_root": null
        });
        let parsed: StoredSession = serde_json::from_value(legacy).unwrap();
        assert!(matches!(
            parsed,
            StoredSession::Dd {
                uid,
                ntes_yd_sess,
                cookie_name: DdSessionCookieName::NtesYdSess,
                ..
            } if uid == "123" && ntes_yd_sess == "legacy-cookie"
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn default_cipher_reports_windows_capability() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            SessionStore::new(dir.path()).save("Author", &modus("Author", "private-token")),
            Err(PublishError::Capability(
                "DPAPI session storage is only available on Windows".into()
            ))
        );
    }
}
