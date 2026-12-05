//! DD installation discovery, native `libnep_wrapper.dll` signing, and account-bound sessions.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use url::Url;

use super::{DdAuthClient, DdSessionCookie, DdSigner, SignedRequest, valid_cookie};
use crate::PublishError;
use crate::session::{SessionStore, StoredSession};

#[cfg(any(windows, test))]
const WRAPPER: &str = "libnep_wrapper.dll";

/// Signs DD UIBox requests through the installed `libnep_wrapper.dll` named C exports.
pub struct NepDllSigner {
    #[cfg(windows)]
    inner: std::sync::Mutex<windows_impl::LoadedNep>,
    #[cfg(not(windows))]
    _unsupported: (),
}

impl NepDllSigner {
    /// Locate and load `libnep_wrapper.dll` from an explicit DD root/version folder or auto-detected install.
    pub fn open(root: Option<&Path>) -> Result<Self, PublishError> {
        let dll_path = resolve_dll(root)?;
        #[cfg(windows)]
        {
            let loaded = windows_impl::LoadedNep::load(&dll_path)?;
            Ok(Self {
                inner: std::sync::Mutex::new(loaded),
            })
        }
        #[cfg(not(windows))]
        {
            let _ = dll_path;
            Err(PublishError::Capability(
                "DD native libnep_wrapper.dll signing is only available on Windows".into(),
            ))
        }
    }
}

impl DdSigner for NepDllSigner {
    fn sign(&self, url: &Url, body: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
        self.sign_with_session(url, body, "", "")
    }

    fn sign_with_session(
        &self,
        url: &Url,
        body: Option<&[u8]>,
        token: &str,
        timestamp: &str,
    ) -> Result<SignedRequest, PublishError> {
        #[cfg(windows)]
        {
            let guard = self
                .inner
                .lock()
                .map_err(|_| PublishError::Protocol("DD native signer lock poisoned".into()))?;
            let signed_url = guard.sign(
                url.as_str(),
                body,
                &[("x-w163-token", token), ("x-timestamp", timestamp)],
            )?;
            Ok(SignedRequest {
                url: signed_url,
                headers: Vec::new(),
            })
        }
        #[cfg(not(windows))]
        {
            let _ = (url, body, token, timestamp);
            Err(PublishError::Capability(
                "DD native libnep_wrapper.dll signing is only available on Windows".into(),
            ))
        }
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW, SetDllDirectoryW,
    };

    use crate::PublishError;

    static DLL_DIR_LOCK: Mutex<()> = Mutex::new(());

    type AppendExtraArgsFn =
        unsafe extern "C" fn(*mut c_void, *const u8, usize, *const u8, usize) -> *mut c_void;
    type FreeExtraArgsFn = unsafe extern "C" fn(*mut c_void);
    type SignCallbackFn = unsafe extern "C" fn(c_int, *const c_char, *mut c_void);
    type GetSignedUrlFn =
        unsafe extern "C" fn(*const c_char, *mut c_void, SignCallbackFn, *mut c_void);
    type PostSignedUrlFn = unsafe extern "C" fn(
        *const c_char,
        *const u8,
        usize,
        *mut c_void,
        SignCallbackFn,
        *mut c_void,
    );

    pub(super) struct LoadedNep {
        module: HMODULE,
        dll_dir: Vec<u16>,
        append_extra_args: AppendExtraArgsFn,
        free_extra_args: FreeExtraArgsFn,
        get_signed_url: GetSignedUrlFn,
        post_signed_url: PostSignedUrlFn,
    }

    // SAFETY: Access to `LoadedNep` is exclusively serialized by `NepDllSigner`'s `Mutex`.
    unsafe impl Send for LoadedNep {}

    impl Drop for LoadedNep {
        fn drop(&mut self) {
            if !self.module.is_null() {
                // SAFETY: `self.module` was returned by `LoadLibraryExW` and is freed once.
                unsafe {
                    FreeLibrary(self.module);
                }
            }
        }
    }

    struct DllDirGuard;

    impl Drop for DllDirGuard {
        fn drop(&mut self) {
            // SAFETY: Passing NULL restores the default Windows DLL search order.
            unsafe {
                SetDllDirectoryW(std::ptr::null());
            }
        }
    }

    struct ExtraArgsGuard {
        ptr: *mut c_void,
        free_fn: FreeExtraArgsFn,
    }

    impl Drop for ExtraArgsGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                // SAFETY: `self.ptr` was allocated by `appendExtraArgs` and is freed once.
                unsafe {
                    (self.free_fn)(self.ptr);
                }
            }
        }
    }

    struct CallbackCapture {
        code: Option<c_int>,
        url: Option<String>,
    }

    unsafe extern "C" fn capture_signed_url(code: c_int, data: *const c_char, ctx: *mut c_void) {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `ctx` points to a valid `CallbackCapture` on the caller stack for the call duration.
        let out = unsafe { &mut *(ctx.cast::<CallbackCapture>()) };
        out.code = Some(code);
        if !data.is_null() {
            // SAFETY: `libnep_wrapper.dll` passes a NUL-terminated C string during the callback.
            let text = unsafe { CStr::from_ptr(data) }
                .to_string_lossy()
                .into_owned();
            out.url = Some(text);
        }
    }

    fn wide_nul(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    fn resolve_export(module: HMODULE, name: &[u8]) -> Result<*const c_void, PublishError> {
        // SAFETY: `module` is valid and `name` is NUL-terminated ASCII.
        let sym = unsafe { GetProcAddress(module, name.as_ptr()) };
        sym.map(|ptr| ptr as *const c_void).ok_or_else(|| {
            PublishError::Capability("DD libnep_wrapper.dll is missing required NEP exports".into())
        })
    }

    impl LoadedNep {
        pub(super) fn load(dll_path: &Path) -> Result<Self, PublishError> {
            let parent = dll_path.parent().ok_or_else(|| {
                PublishError::Capability(
                    "DD libnep_wrapper.dll path has no parent directory".into(),
                )
            })?;
            let _dir_lock = DLL_DIR_LOCK
                .lock()
                .map_err(|_| PublishError::Protocol("DD DLL loader lock poisoned".into()))?;
            let parent_wide = wide_nul(parent);
            // SAFETY: `parent_wide` is NUL-terminated UTF-16 and lives across `SetDllDirectoryW`.
            let _guard = unsafe {
                SetDllDirectoryW(parent_wide.as_ptr());
                DllDirGuard
            };
            let dll_wide = wide_nul(dll_path);
            // SAFETY: `dll_wide` is a valid NUL-terminated UTF-16 path.
            let module = unsafe {
                LoadLibraryExW(
                    dll_wide.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_WITH_ALTERED_SEARCH_PATH,
                )
            };
            if module.is_null() {
                return Err(PublishError::Capability(
                    "failed to load DD libnep_wrapper.dll".into(),
                ));
            }
            // SAFETY: Each export signature matches `libnep_wrapper.dll`'s C ABI verified from `nep_wrapper.pyc`.
            let loaded = (|| unsafe {
                let append_extra_args: AppendExtraArgsFn =
                    std::mem::transmute(resolve_export(module, b"appendExtraArgs\0")?);
                let free_extra_args: FreeExtraArgsFn =
                    std::mem::transmute(resolve_export(module, b"freeExtraArgs\0")?);
                let get_signed_url: GetSignedUrlFn =
                    std::mem::transmute(resolve_export(module, b"getHttpGetSignedUrl\0")?);
                let post_signed_url: PostSignedUrlFn =
                    std::mem::transmute(resolve_export(module, b"getHttpPostSignedUrl\0")?);
                Ok(Self {
                    module,
                    dll_dir: parent_wide,
                    append_extra_args,
                    free_extra_args,
                    get_signed_url,
                    post_signed_url,
                })
            })();
            if loaded.is_err() {
                // SAFETY: `module` is valid and will not be wrapped in `LoadedNep`.
                unsafe {
                    FreeLibrary(module);
                }
            }
            loaded
        }

        pub(super) fn sign(
            &self,
            url: &str,
            body: Option<&[u8]>,
            extra: &[(&str, &str)],
        ) -> Result<String, PublishError> {
            let url_c = CString::new(url)
                .map_err(|_| PublishError::Input("DD URL contains NUL byte".into()))?;
            let _dir_lock = DLL_DIR_LOCK
                .lock()
                .map_err(|_| PublishError::Protocol("DD DLL loader lock poisoned".into()))?;
            // SAFETY: `self.dll_dir` is NUL-terminated UTF-16 and kept set while `libnep_wrapper.dll` may lazily load `libnep.dll`.
            let _dir_guard = unsafe {
                SetDllDirectoryW(self.dll_dir.as_ptr());
                DllDirGuard
            };
            let mut args_guard = ExtraArgsGuard {
                ptr: std::ptr::null_mut(),
                free_fn: self.free_extra_args,
            };
            for (k, v) in extra {
                let kb = k.as_bytes();
                let vb = v.as_bytes();
                // SAFETY: `kb` and `vb` are valid byte slices for the duration of the call.
                args_guard.ptr = unsafe {
                    (self.append_extra_args)(
                        args_guard.ptr,
                        kb.as_ptr(),
                        kb.len(),
                        vb.as_ptr(),
                        vb.len(),
                    )
                };
            }
            let mut capture = CallbackCapture {
                code: None,
                url: None,
            };
            let ctx = (&mut capture as *mut CallbackCapture).cast::<c_void>();
            // SAFETY: `url_c`, `body`, `args_guard.ptr`, and `ctx` remain valid for the synchronous FFI call.
            unsafe {
                if let Some(bytes) = body {
                    (self.post_signed_url)(
                        url_c.as_ptr(),
                        bytes.as_ptr(),
                        bytes.len(),
                        args_guard.ptr,
                        capture_signed_url,
                        ctx,
                    );
                } else {
                    (self.get_signed_url)(url_c.as_ptr(), args_guard.ptr, capture_signed_url, ctx);
                }
            }
            match (capture.code, capture.url) {
                (Some(1), Some(signed)) if !signed.is_empty() => Ok(signed),
                _ => Err(PublishError::Capability(
                    "DD libnep_wrapper.dll failed to sign request".into(),
                )),
            }
        }
    }
}

/// Locate the installed wrapper for diagnostics or a provider supplied by DD.
pub fn resolve_dll(root: Option<&Path>) -> Result<PathBuf, PublishError> {
    #[cfg(not(windows))]
    {
        let _ = root;
        Err(PublishError::Capability(
            "DD native libnep_wrapper.dll signing is only available on Windows".into(),
        ))
    }
    #[cfg(windows)]
    {
        if let Some(root) = root {
            return installed_dll(root);
        }
        let mut roots = vec![PathBuf::from(r"D:\Software\NetEaseDD")];
        for key in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(base) = std::env::var_os(key).map(PathBuf::from) {
                roots.extend(
                    ["NetEase/DD", "NetEase/NetEaseDD", "NetEaseDD"].map(|dir| base.join(dir)),
                );
            }
        }
        roots
            .iter()
            .find_map(|root| installed_dll(root).ok())
            .ok_or_else(|| {
                PublishError::Capability(
                    "DD installation was not found; select its installation or version directory"
                        .into(),
                )
            })
    }
}

#[cfg(any(windows, test))]
fn installed_dll(root: &Path) -> Result<PathBuf, PublishError> {
    let missing = || {
        PublishError::Capability(
            "DD installation is missing version.json or libnep_wrapper.dll".into(),
        )
    };
    let direct = root.join(WRAPPER);
    let dll = if direct.is_file() {
        direct
    } else {
        let contents = std::fs::read(root.join("version.json")).map_err(|_| missing())?;
        let value: serde_json::Value = serde_json::from_slice(&contents).map_err(|_| missing())?;
        let version = value["version"]
            .as_str()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(missing)?;
        root.join(version).join(WRAPPER)
    };
    if !dll.is_file() {
        return Err(missing());
    }
    dll.canonicalize().map_err(|_| missing())
}

/// Binds the server clock and distinct cookie/token credentials to the authenticated account.
pub struct DdSessionSigner<S> {
    auth: DdAuthClient,
    provider: S,
    session: StoredSession,
    store: Option<Arc<SessionStore>>,
    server_ts: u64,
    sampled_at: Instant,
}

impl<S: DdSigner> DdSessionSigner<S> {
    /// Exchange the cookie on open even if the persisted short-lived token has expired.
    pub async fn open(
        auth: DdAuthClient,
        provider: S,
        session: StoredSession,
        store: Option<Arc<SessionStore>>,
    ) -> Result<Self, PublishError> {
        let mut signer = Self {
            auth,
            provider,
            session,
            store,
            server_ts: 0,
            sampled_at: Instant::now(),
        };
        signer.refresh().await?;
        Ok(signer)
    }

    /// Refresh both credentials and the clock without resubmitting a publishing operation.
    pub async fn refresh(&mut self) -> Result<(), PublishError> {
        let StoredSession::Dd {
            uid,
            ntes_yd_sess,
            cookie_name,
            dd_root,
            ..
        } = &self.session
        else {
            return Err(PublishError::Capability(
                "select a DD publishing session".into(),
            ));
        };
        if !valid_cookie(ntes_yd_sess) {
            return Err(PublishError::Input("invalid DD session cookie".into()));
        }
        let cookie = DdSessionCookie {
            name: *cookie_name,
            value: ntes_yd_sess.clone(),
        };
        let ts = self.auth.server_time().await?;
        let sample = Instant::now();
        let mut updated = self.auth.exchange_at(&cookie, &self.provider, ts).await?;
        if updated.account_id() != uid {
            return Err(PublishError::Capability(
                "DD refreshed session belongs to a different account".into(),
            ));
        }
        if let StoredSession::Dd { dd_root: root, .. } = &mut updated {
            root.clone_from(dd_root);
        }
        if let Some(store) = &self.store {
            store.renew(uid, &self.session, &updated)?;
        }
        self.session = updated;
        self.server_ts = ts;
        self.sampled_at = sample;
        Ok(())
    }

    pub fn session(&self) -> &StoredSession {
        &self.session
    }
}

impl<S: DdSigner> DdSigner for DdSessionSigner<S> {
    fn account_id(&self) -> Option<&str> {
        Some(self.session.account_id())
    }

    fn sign(&self, url: &Url, body: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
        if url.origin() != self.auth.api.origin.origin() || !super::http::clean_url(url) {
            return Err(PublishError::Capability(
                "DD session is bound to another endpoint".into(),
            ));
        }
        let StoredSession::Dd {
            token: Some(token),
            ntes_yd_sess,
            cookie_name,
            ..
        } = &self.session
        else {
            return Err(PublishError::Capability(
                "DD session has no publishing token".into(),
            ));
        };
        let ts = self
            .server_ts
            .saturating_add(self.sampled_at.elapsed().as_secs())
            .to_string();
        let mut request = self.provider.sign_with_session(url, body, token, &ts)?;
        request.headers.retain(|(k, _)| {
            !["cookie", "x-w163-token", "x-timestamp"]
                .iter()
                .any(|name| k.eq_ignore_ascii_case(name))
        });
        request.headers.extend([
            (
                "cookie".into(),
                format!("{}={ntes_yd_sess}", cookie_name.as_str()),
            ),
            ("x-w163-token".into(), token.clone()),
            ("x-timestamp".into(), ts),
        ]);
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dd_version_root_and_direct_installation() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("100131");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(root.join("version.json"), r#"{"version":"100131"}"#).unwrap();
        assert!(matches!(
            installed_dll(root),
            Err(PublishError::Capability(_))
        ));
        let dll = dir.join(WRAPPER);
        std::fs::write(&dll, []).unwrap();
        assert_eq!(installed_dll(root).unwrap(), dll.canonicalize().unwrap());
        assert_eq!(installed_dll(&dir).unwrap(), installed_dll(root).unwrap());
        std::fs::write(root.join("version.json"), r#"{"version":"../100131"}"#).unwrap();
        assert!(installed_dll(root).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn nep_dll_signs_get_and_post_when_dd_installed() {
        let Ok(signer) = NepDllSigner::open(None) else {
            return;
        };
        let get_url = Url::parse("https://uiapi.w.163.com/backup/list").unwrap();
        let signed_get = signer
            .sign_with_session(&get_url, None, "", "1700000000")
            .unwrap();
        let parsed_get = Url::parse(&signed_get.url).unwrap();
        assert_eq!(parsed_get.origin(), get_url.origin());
        assert_eq!(parsed_get.path(), get_url.path());
        assert!(parsed_get.query().is_some_and(|q| !q.is_empty()));

        let post_url = Url::parse("https://uiapi.w.163.com/addon/addon_list").unwrap();
        let signed_post = signer
            .sign_with_session(&post_url, Some(br#"{"page":1}"#), "", "1700000000")
            .unwrap();
        let parsed_post = Url::parse(&signed_post.url).unwrap();
        assert_eq!(parsed_post.origin(), post_url.origin());
        assert_eq!(parsed_post.path(), post_url.path());
        assert!(parsed_post.query().is_some_and(|q| !q.is_empty()));
    }

    #[cfg(not(windows))]
    #[test]
    fn dd_unsupported_platform_reports_capability() {
        assert!(matches!(
            resolve_dll(None),
            Err(PublishError::Capability(_))
        ));
    }
}
