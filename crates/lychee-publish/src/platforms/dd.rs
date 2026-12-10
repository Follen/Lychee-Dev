//! NetEase DD publishing, QR login, and readback for the selected author.
#[path = "dd_backup.rs"]
pub mod backup;
#[path = "dd_nep.rs"]
pub mod nep;
#[path = "dd_share.rs"]
pub(crate) mod share;
use backup::{backup_bundle, backup_components_match, backup_projection};
use share::ShareFormMode;

use crate::session::{DdSessionCookieName, QrPollState, StoredSession};
use reqwest::header::HeaderMap;
use serde_json::Map;

use std::collections::{BTreeSet, HashSet};

#[cfg(test)]
use md5::{Digest, Md5};
use reqwest::Method;
use reqwest::header::{HeaderName, HeaderValue};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use super::archive;
use super::http::{self, Http, identifier, input, number, positive, protocol, required_id};
use crate::journal::SubmissionEvidence;
use crate::metadata::{Fields, non_blank};

use crate::{
    Action, Artifact, CatalogReport, Deletion, DiagnosticStage, E2E_SWEEP_PREFIX, Operation,
    PlatformId, PreflightCheck, PreflightReport, ProblemDetail, PublishError, PublishPlatform,
    PublishRequest, Readback, ReadbackOutcome, Receipt, Resource, Submission, SweepCandidate,
    SweepFailure, SweepReport,
};

pub const ORIGIN: &str = "https://uiapi.w.163.com";
const STORAGE_HOSTS: &[&str] = &[
    "a19-ui-res.s3v2.nie.netease.com",
    "a19-ui-media.s3v2.nie.netease.com",
    "uiapi.w.163.com",
    "uires.w.163.com",
];
const ZIP_MIME: &str = "application/x-zip-compressed";
pub const QR_ORIGIN: &str = "https://q.reg.163.com";
const SHARE_GROUPS: [&str; 6] = [
    "known_addon",
    "unknown_addon",
    "known_wa",
    "unknown_wa",
    "material",
    "font",
];
/// Field-ownership allowlists: only client-owned writable keys are carried from DD detail
/// into `/modify` requests so server-computed read-only fields can never trigger HTTP 422.
const DD_PLUGIN_WRITABLE_FIELDS: &[&str] = &[
    "addon_type",
    "author_words",
    "brief_desc",
    "buy_life_type",
    "buy_url",
    "category_id",
    "category_ids",
    "channel_id",
    "channel_type",
    "contact",
    "creation_statement",
    "dependencies",
    "desc",
    "description",
    "detail_imgs",
    "detail_url",
    "display_imgs",
    "extension",
    "extra",
    "file_install_path",
    "folder_names",
    "folders",
    "game_type",
    "game_versions",
    "github_url",
    "homepage",
    "html_desc",
    "icon",
    "install_path",
    "is_open",
    "is_top",
    "jump_room",
    "logo",
    "name",
    "need_anchor_vip",
    "need_buy",
    "open",
    "price",
    "price_fen",
    "primary_category_id",
    "qq_group",
    "release_type",
    "remark",
    "room_id",
    "scope",
    "second_category_ids",
    "share_code_life_type",
    "sort",
    "support_url",
    "sync_room",
    "toc_name",
    "update_desc",
    "url",
    "version",
    "video_url",
    "vip_levels",
];
const DD_WA_WRITABLE_FIELDS: &[&str] = &[
    "name",
    "version",
    "content",
    "brief_desc",
    "desc",
    "description",
    "html_desc",
    "update_desc",
    "icon",
    "display_imgs",
    "detail_imgs",
    "category_id",
    "category_ids",
    "second_category_ids",
    "game_type",
    "game_version",
    "game_versions",
    "file_install_path",
    "file_path",
    "with_file",
    "parse_wa_id",
    "parse_wa_uid",
    "scope",
    "creation_statement",
    "buy_life_type",
    "share_code_life_type",
    "channel_id",
    "channel_type",
    "jump_room",
    "room_id",
    "sync_room",
    "need_anchor_vip",
    "vip_levels",
    "need_buy",
    "price",
    "price_fen",
    "video_url",
    "extension",
    "url",
    "remark",
    "is_open",
    "open",
];
pub(crate) const DD_SHARE_WRITABLE_FIELDS: &[&str] = &[
    "backup_sn",
    "with_associate",
    "associated_acts",
    "title",
    "name",
    "brief_desc",
    "desc",
    "description",
    "html_desc",
    "update_desc",
    "display_imgs",
    "detail_imgs",
    "icon",
    "scope",
    "creation_statement",
    "buy_life_type",
    "share_code_life_type",
    "channel_id",
    "channel_type",
    "jump_room",
    "room_id",
    "sync_room",
    "need_anchor_vip",
    "need_buy",
    "price",
    "price_fen",
    "vip_levels",
    "category_id",
    "category_ids",
    "second_category_ids",
    "known_addon",
    "unknown_addon",
    "known_wa",
    "unknown_wa",
    "material",
    "font",
    "wtf",
    "retail_ui_config",
    "video_url",
    "extension",
    "remark",
    "is_open",
    "open",
];

/// Authorization returned by an integration using an explicitly supplied DD session.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct SignedRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for SignedRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SignedRequest")
            .finish_non_exhaustive()
    }
}

/// Signs an explicitly scoped DD request using the caller's authorized session.
pub trait DdSigner: Send + Sync {
    fn sign(&self, url: &Url, body: Option<&[u8]>) -> Result<SignedRequest, PublishError>;

    fn account_id(&self) -> Option<&str> {
        None
    }

    /// Sign a request with the same token and server timestamp sent on the wire.
    fn sign_with_session(
        &self,
        url: &Url,
        body: Option<&[u8]>,
        _token: &str,
        _timestamp: &str,
    ) -> Result<SignedRequest, PublishError> {
        self.sign(url, body)
    }
}

/// Existing name for the caller-provided DD signer contract.
pub use DdSigner as Signer;

/// NetEase DD add-on, WeakAura and backup adapter.
pub struct Dd<S> {
    http: Http,
    signer: S,
    binding: String,
}

impl<S: DdSigner> Dd<S> {
    /// Select the production publishing origin and an explicit author identity.
    ///
    /// # Errors
    ///
    /// Returns an error if the author identity is invalid.
    pub fn new(author: &str, signer: S) -> Result<Self, PublishError> {
        Self::with_endpoint(author, ORIGIN, signer)
    }

    /// Use the fixed publishing API or a literal loopback fixture endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error if the author identity or endpoint is invalid.
    pub fn with_endpoint(author: &str, origin: &str, signer: S) -> Result<Self, PublishError> {
        let http = Http::new(origin, "uiapi.w.163.com")?;
        let binding = http.binding(author)?;
        if signer.account_id().is_some_and(|uid| uid != author) {
            return Err(PublishError::Capability(
                "DD session belongs to another publishing account".into(),
            ));
        }
        Ok(Self {
            http,
            signer,
            binding,
        })
    }

    async fn call(
        &self,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<Value, PublishError> {
        let (raw, signed) = self.raw_call(path, query, body).await?;
        let write = body.is_some() && path != "/addon/addon_list";
        envelope(&raw, write).map_err(|error| {
            error.redact_if("DD request failed", |msg| {
                signed.headers.iter().any(|(key, value)| {
                    if key.eq_ignore_ascii_case("cookie") {
                        http::cookie_echo(value, msg)
                    } else {
                        (!value.is_empty() && msg.contains(value))
                            || (key.eq_ignore_ascii_case("authorization")
                                || key.to_ascii_lowercase().starts_with("x-"))
                                && value.split_whitespace().any(|part| msg.contains(part))
                    }
                })
            })
        })
    }

    async fn raw_call(
        &self,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<(http::RawResponse, SignedRequest), PublishError> {
        let mut url = self.http.route(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let raw = body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|_| input("invalid DD body"))?;
        let signed = self.signer.sign(&url, raw.as_deref())?;
        let mut req = signed_request(
            &self.http,
            &url,
            &signed,
            if raw.is_some() {
                Method::POST
            } else {
                Method::GET
            },
            &[],
        )?;
        if let Some(bytes) = raw {
            req = req
                .header("Content-Type", "application/json;charset=UTF-8")
                .body(bytes);
        }
        Ok((http::raw(req).await?, signed))
    }

    async fn put(&self, url: Url, bytes: Vec<u8>) -> Result<(), PublishError> {
        self.put_with_mime(url, ZIP_MIME, bytes).await
    }

    async fn put_with_mime(
        &self,
        url: Url,
        default_mime: &str,
        bytes: Vec<u8>,
    ) -> Result<(), PublishError> {
        let header = |key: &str, default: &str| {
            url.query_pairs()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map_or_else(|| default.to_owned(), |(_, v)| v.into_owned())
        };
        let mime = header("Content-Type", default_mime);
        let acl = header("x-amz-acl", "public-read");
        http::send_storage(
            self.http
                .client
                .put(url)
                .header("Content-Type", mime)
                .header("x-amz-acl", acl)
                .body(bytes),
        )
        .await?;
        Ok(())
    }

    async fn media_grant(
        &self,
        resource: Resource,
        image: &http::LocalImage,
    ) -> Result<(Url, Url), PublishError> {
        let mut query = vec![
            ("file_type", "a19-ui-media"),
            ("business_id", "img"),
            ("mime_type", image.mime),
        ];
        if resource == Resource::Plugin {
            query.push(("file_name", ""));
        }
        let value = self.call("/file/upload", &query, None).await?;
        let grant = &value["result"];
        let upload = self.storage(&grant["url"])?;
        let download = self.storage(&grant["d_url"])?;
        if download.query().is_some()
            || number(&grant["maxSize"])
                .is_some_and(|limit| limit > 0 && limit < image.bytes.len() as u64)
        {
            return Err(protocol("invalid DD media grant"));
        }
        Ok((upload, download))
    }

    async fn plugin_grant(&self, artifact: &Artifact) -> Result<(Url, Url), PublishError> {
        let value = self
            .call(
                "/file/upload",
                &[
                    ("file_type", "a19-ui-res"),
                    ("business_id", "addon"),
                    ("mime_type", ZIP_MIME),
                    ("file_name", "addon.zip"),
                ],
                None,
            )
            .await?;
        let grant = &value["result"];
        let upload = self.storage(&grant["url"])?;
        let download = self.storage(&grant["d_url"])?;
        if download.query().is_some()
            || number(&grant["maxSize"])
                .is_some_and(|limit| limit > 0 && limit < artifact.bytes().len() as u64)
        {
            return Err(protocol("invalid DD archive grant"));
        }
        Ok((upload, download))
    }

    fn storage(&self, raw: &Value) -> Result<Url, PublishError> {
        self.http.storage_url_with_upgrade(
            raw.as_str()
                .ok_or_else(|| protocol("DD storage URL is missing"))?,
            STORAGE_HOSTS,
            &["a19-ui-res.s3v2.nie.netease.com"],
        )
    }

    async fn backup_rows(&self) -> Result<Vec<Value>, PublishError> {
        let reply = self.call("/backup/list", &[], None).await?;
        let rows = items(&reply["result"])?;
        let mut ids = HashSet::new();
        for row in rows {
            if !ids.insert(required_id(&row["sn"])?) {
                return Err(protocol("DD backup list repeats identities"));
            }
        }
        if total(&reply)?.is_some_and(|total| total != rows.len() as u64) {
            return Err(protocol("DD backup list is incomplete"));
        }
        Ok(rows.clone())
    }

    async fn backup_references(
        &self,
        remote_id: &str,
        backups: &[Value],
    ) -> Result<(), PublishError> {
        let games = self.call("/game_type/list", &[], None).await?;
        let mut game_types = BTreeSet::new();
        let catalog = items(&games["result"])?;
        if total(&games)?.is_some_and(|n| n != catalog.len() as u64) {
            return Err(protocol("DD game catalog is incomplete"));
        }
        for row in catalog {
            let game = game_type(row).ok_or_else(|| protocol("DD game type is missing"))?;
            if !game_types.insert(game) {
                return Err(protocol("DD game catalog repeats identities"));
            }
        }
        if game_types.is_empty() {
            return Err(protocol("DD returned no game types"));
        }
        game_types.extend(backups.iter().filter_map(game_type));

        for game in game_types {
            let game = game.to_string();
            for row in self.author_rows(Resource::Share, &game).await? {
                let backup = if let Some(id) = identifier(&row["backup_sn"]) {
                    id
                } else {
                    let detail = self
                        .detail(Resource::Share, &game, &resource_id(&row)?)
                        .await?;
                    required_id(&detail["backup_sn"])?
                };
                if backup == remote_id {
                    return Err(PublishError::Rejected(
                        "DD backup has a public share".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    async fn author_rows(
        &self,
        resource: Resource,
        game: &str,
    ) -> Result<Vec<Value>, PublishError> {
        if resource == Resource::Backup {
            return self.backup_rows().await;
        }
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        let mut expected = None;
        for page in 1..=1000 {
            let reply = if resource == Resource::Plugin {
                self.call("/addon/addon_list",&[],Some(&json!({"game_type":game.parse::<u64>().map_err(|_|input("invalid DD game type"))?, "category":0,"name_or_author_name_or_share_code":"","sort_type":1,"origin":"created","page":page,"size":100}))).await?
            } else {
                let path = match resource {
                    Resource::WeakAura => "/wa/list",
                    Resource::Share => "/share/list",
                    _ => return Err(input("unsupported DD author list")),
                };
                self.call(
                    path,
                    &[
                        ("game_type", game),
                        ("origin", "created"),
                        ("page", &page.to_string()),
                        ("size", "100"),
                        ("search_type", "title_or_author_nick_or_share_code"),
                        ("sort_type", "mtime"),
                    ],
                    None,
                )
                .await?
            };
            let rows = items(&reply["result"])?;
            if let Some(count) = total(&reply)? {
                if expected.is_some_and(|n| n != count) {
                    return Err(protocol("DD author list total changed"));
                }
                expected = Some(count);
            }
            for row in rows {
                if !seen.insert(resource_id(row)?) {
                    return Err(protocol("DD author list repeats identities"));
                }
            }
            all.extend_from_slice(rows);
            if rows.len() > 100
                || expected.is_some_and(|n| {
                    all.len() as u64 > n || rows.is_empty() && (all.len() as u64) < n
                })
            {
                return Err(protocol("inconsistent DD author list"));
            }
            if expected.map_or(rows.len() < 100, |n| all.len() as u64 == n) {
                return Ok(all);
            }
        }
        Err(protocol("DD author list exceeded its pagination limit"))
    }

    async fn detail(
        &self,
        resource: Resource,
        game: &str,
        sn: &str,
    ) -> Result<Value, PublishError> {
        let mut query = vec![("sn", sn)];
        let path = match resource {
            Resource::Plugin => {
                query.push(("game_type", game));
                "/addon/detail_v2"
            }
            Resource::WeakAura => "/wa/detail",
            Resource::Share => "/share/detail",
            Resource::Backup => "/backup/detail",
            Resource::Project => return Err(input("unsupported DD resource")),
        };
        let mut reply = self.call(path, &query, None).await?;
        let mut value = reply["result"].take();
        if value.as_array().is_some_and(|v| v.len() == 1) {
            value = value[0].take();
        }
        if resource_id(&value)? != sn {
            return Err(protocol("DD detail returned a different resource identity"));
        }
        Ok(value)
    }

    async fn plugin_versions(&self, sn: &str, game: &str) -> Result<Vec<Value>, PublishError> {
        let mut all = Vec::new();
        let mut seen = HashSet::new();
        let mut expected = None;
        for page in 1..=20 {
            let page_str = page.to_string();
            let reply = self
                .call(
                    "/addon/addon_versions",
                    &[("sn", sn), ("game_type", game), ("page", &page_str)],
                    None,
                )
                .await?;
            let rows = items(&reply["result"])?;
            let before = all.len();
            for row in rows {
                let key = identifier(&row["sn"])
                    .or_else(|| row["version"].as_str().map(str::to_owned))
                    .unwrap_or_else(|| http::fingerprint(row));
                if seen.insert(key) {
                    all.push(row.clone());
                }
            }
            if let Some(count) = total(&reply)? {
                if expected.is_some_and(|prev| prev != count) {
                    return Err(protocol("DD plugin version pagination changed"));
                }
                expected = Some(count);
                if all.len() as u64 >= count {
                    return Ok(all);
                }
            }
            if rows.is_empty() || all.len() == before || expected.is_none() {
                return Ok(all);
            }
        }
        Ok(all)
    }

    async fn version_archive(
        &self,
        sn: &str,
        game: &str,
        latest_sn: Option<&str>,
        version: Option<&str>,
    ) -> Result<Option<String>, PublishError> {
        let versions = self.plugin_versions(sn, game).await?;
        let row = versions.iter().find(|row| match latest_sn {
            Some(id) => identifier(&row["sn"]).as_deref() == Some(id),
            None => version.is_some_and(|v| row["version"].as_str() == Some(v)),
        });
        Ok(row
            .and_then(|r| r["file_path"].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned))
    }

    async fn verify_with_diagnostic(
        &self,
        operation: &Operation,
        sn: &str,
        author_rows: Option<&[Value]>,
    ) -> Result<ReadbackOutcome, PublishError> {
        let resource = operation.target.resource;
        let game = &operation.target.project;
        let receipt = Receipt {
            remote_id: sn.to_owned(),
        };
        let detail = self.detail(resource, game, sn).await?;
        if !matches_game(&detail, game)
            && !(resource == Resource::Share
                && detail["game_type"].is_null()
                && detail["game_types"].is_null())
        {
            return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                DiagnosticStage::Readback,
                vec!["game_type".into()],
                "DD resource game_type does not match target.project",
            )));
        }
        if resource == Resource::Backup {
            if !operation.finalizing {
                return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "DD backup finalization has not been recorded",
                )));
            }
            if !backup_components_match(&detail, operation.backup_components.as_ref()) {
                return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                    DiagnosticStage::Readback,
                    vec!["backup_components".into()],
                    "DD backup component digests do not match local archive",
                )));
            }
            let projection_ok = backup_projection(&detail).is_some_and(|projection| {
                let expected = operation.evidence.as_ref();
                expected == Some(&http::fingerprint(&projection))
                    || expected == Some(&http::fingerprint(&projection["groups"]))
            });
            if !projection_ok {
                return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                    DiagnosticStage::Readback,
                    vec!["backup_manifest".into()],
                    "DD backup manifest projection does not match uploaded manifest",
                )));
            }
            let listed = self
                .backup_rows()
                .await?
                .iter()
                .any(|row| identifier(&row["sn"]).as_deref() == Some(sn));
            return Ok(if listed {
                ReadbackOutcome::verified(receipt)
            } else {
                ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "DD backup is not yet visible in /backup/list",
                ))
            });
        }
        let mut fields = detail
            .as_object()
            .cloned()
            .ok_or_else(|| protocol("invalid DD detail"))?;
        if resource == Resource::Plugin {
            project_latest(&mut fields);
            if number(&detail["status"]) == Some(3)
                && !fields.get("detail_url").is_some_and(non_blank)
            {
                if operation.action == Action::Update {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("status=3".into()),
                        "DD plugin update is awaiting moderation review (status 3)",
                    )));
                }
                if !operation.finalizing || operation.evidence.is_none() {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("status=3".into()),
                        "DD plugin submission is awaiting moderation review (status 3)",
                    )));
                }
                let owned;
                let rows = if let Some(rows) = author_rows {
                    rows
                } else {
                    owned = self.author_rows(resource, game).await?;
                    &owned
                };
                if !rows
                    .iter()
                    .any(|v| identifier(&v["sn"]).as_deref() == Some(sn))
                {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("status=3".into()),
                        "DD plugin awaiting review is not yet visible in author list",
                    )));
                }
                let versions = self.plugin_versions(sn, game).await?;
                // Review hides latest_version until approval. A version row proves submission visibility.
                let matched = versions.iter().any(|version| {
                    let mut published = fields.clone();
                    for key in ["version", "release_type", "game_versions"] {
                        if let Some(v) = version.get(key).filter(|v| !v.is_null()) {
                            published.insert(key.into(), v.clone());
                        }
                    }
                    evidence_diff(operation, &Value::Object(published)).is_ok()
                });
                return Ok(if matched {
                    ReadbackOutcome::verified(receipt)
                } else {
                    ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("status=3".into()),
                        "DD plugin is awaiting moderation review (status 3)",
                    ))
                });
            }
        }
        if resource == Resource::Share {
            let owned;
            let rows = if let Some(rows) = author_rows {
                rows
            } else {
                owned = self.author_rows(resource, game).await?;
                &owned
            };
            if detail["audit_state"] == "rejected"
                || rows.iter().any(|row| {
                    resource_id(row).ok().as_deref() == Some(sn) && row["audit_state"] == "rejected"
                })
            {
                return Ok(ReadbackOutcome::rejected(ProblemDetail::rejected(
                    DiagnosticStage::Readback,
                    Some("audit_state=rejected".into()),
                    "DD share was rejected during moderation review",
                )));
            }
            if detail["audit_state"] == "not_ready"
                || !rows.iter().any(|row| {
                    resource_id(row).ok().as_deref() == Some(sn)
                        && row["audit_state"] != "not_ready"
                })
            {
                return Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                    DiagnosticStage::Readback,
                    Some("audit_state=not_ready".into()),
                    "DD share is awaiting moderation review (audit_state not_ready)",
                )));
            }
        }
        let fields = Value::Object(fields);
        if let Err(mismatched) = evidence_diff(operation, &fields) {
            if resource == Resource::Plugin && number(&detail["status"]) == Some(3) {
                return Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                    DiagnosticStage::Readback,
                    Some("status=3".into()),
                    format!(
                        "DD plugin update is awaiting moderation review (status 3; pending fields: {})",
                        mismatched.join(", ")
                    ),
                )));
            }
            return Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                DiagnosticStage::Readback,
                mismatched,
                "DD readback metadata does not yet match submitted fields",
            )));
        }
        let Some(digest) = &operation.artifact else {
            return Ok(if operation.evidence.is_some() {
                ReadbackOutcome::verified(receipt)
            } else {
                ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "DD operation has no recorded evidence fingerprint",
                ))
            });
        };
        match resource {
            Resource::Plugin => {
                let path = if let Some(path) = fields["detail_url"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                {
                    Some(path.to_owned())
                } else {
                    self.version_archive(
                        sn,
                        game,
                        identifier(&detail["latest_version"]["sn"]).as_deref(),
                        fields["version"].as_str(),
                    )
                    .await?
                };
                let Some(path) = path else {
                    return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                        DiagnosticStage::Readback,
                        "DD plugin readback omitted detail_url and version file_path",
                    )));
                };
                let url = self.storage(&json!(path))?;
                if url.query().is_some() {
                    return Err(protocol("DD readback requires a stable archive URL"));
                }
                if http::matches_bytes(self.http.client.get(url), digest).await? {
                    Ok(ReadbackOutcome::verified(receipt))
                } else if number(&detail["status"]) == Some(3) {
                    Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        Some("status=3".into()),
                        "DD plugin archive update is awaiting moderation review (status 3)",
                    )))
                } else {
                    Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                        DiagnosticStage::Readback,
                        vec!["artifact".into()],
                        "DD hosted plugin archive bytes do not match uploaded ZIP",
                    )))
                }
            }
            Resource::WeakAura => {
                let text = fields["content"].as_str().unwrap_or("");
                if !text.is_empty() {
                    let raw_match =
                        blake3::hash(text.as_bytes()).to_hex().as_str() == digest.blake3;
                    let lf_match = !raw_match
                        && blake3::hash(http::normalize_newlines(text).as_bytes())
                            .to_hex()
                            .as_str()
                            == digest.blake3;
                    if raw_match || lf_match {
                        Ok(ReadbackOutcome::verified(receipt))
                    } else {
                        Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                            DiagnosticStage::Readback,
                            vec!["content".into()],
                            "DD WeakAura content does not match uploaded text",
                        )))
                    }
                } else if fields["state"] == "not_ready"
                    && fields["audit_state"] == "init"
                    && operation.finalizing
                    && operation.evidence.is_some()
                {
                    let owned;
                    let rows = if let Some(rows) = author_rows {
                        rows
                    } else {
                        owned = self.author_rows(resource, game).await?;
                        &owned
                    };
                    if rows
                        .iter()
                        .any(|row| resource_id(row).ok().as_deref() == Some(sn))
                    {
                        Ok(ReadbackOutcome::verified(receipt))
                    } else {
                        Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                            DiagnosticStage::Readback,
                            Some("audit_state=init".into()),
                            "DD WeakAura is awaiting moderation review",
                        )))
                    }
                } else if fields["state"] == "not_ready"
                    || matches!(
                        fields["audit_state"].as_str(),
                        Some("init" | "pending" | "auditing" | "not_ready")
                    )
                {
                    Ok(ReadbackOutcome::pending(ProblemDetail::awaiting_review(
                        DiagnosticStage::Readback,
                        fields["audit_state"]
                            .as_str()
                            .map(|s| format!("audit_state={s}")),
                        "DD WeakAura is awaiting moderation review",
                    )))
                } else {
                    Ok(ReadbackOutcome::pending(ProblemDetail::mismatch(
                        DiagnosticStage::Readback,
                        vec!["content".into()],
                        "DD WeakAura readback omitted content",
                    )))
                }
            }
            _ => Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                DiagnosticStage::Readback,
                "unsupported DD readback resource",
            ))),
        }
    }

    async fn correlate(
        &self,
        operation: &Operation,
        baseline: &[String],
    ) -> Result<Option<Receipt>, PublishError> {
        Ok(
            match self
                .correlate_with_diagnostic(operation, baseline)
                .await?
                .readback
            {
                Readback::Verified(receipt) => Some(receipt),
                _ => None,
            },
        )
    }

    async fn correlate_with_diagnostic(
        &self,
        operation: &Operation,
        baseline: &[String],
    ) -> Result<ReadbackOutcome, PublishError> {
        let rows = self
            .author_rows(operation.target.resource, &operation.target.project)
            .await?;
        let previous: HashSet<_> = baseline.iter().map(String::as_str).collect();
        let mut found = None;
        let mut last_diagnostic = None;
        for row in &rows {
            let id = resource_id(row)?;
            if previous.contains(id.as_str()) {
                continue;
            }
            let outcome = self
                .verify_with_diagnostic(operation, &id, Some(&rows))
                .await?;
            match outcome.readback {
                Readback::Verified(receipt) => {
                    if found.is_some() {
                        return Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
                            DiagnosticStage::Readback,
                            "multiple DD author records matched the submitted operation",
                        )));
                    }
                    found = Some(receipt);
                }
                Readback::Pending => {
                    if let Some(diag) = outcome.diagnostic {
                        let prefer =
                            matches!(diag.remote_state, Some(crate::RemoteState::AwaitingReview));
                        if prefer || last_diagnostic.is_none() {
                            last_diagnostic = Some(diag);
                        }
                    }
                }
                Readback::Rejected => {
                    return Ok(outcome);
                }
                Readback::Deleted => {}
            }
        }
        Ok(match found {
            Some(receipt) => ReadbackOutcome::verified(receipt),
            None => ReadbackOutcome::pending(last_diagnostic.unwrap_or_else(|| {
                ProblemDetail::pending_visibility(
                    DiagnosticStage::Readback,
                    "DD submission is not yet uniquely matched in author list",
                )
            })),
        })
    }

    async fn submit_backup(
        &self,
        submission: &Submission<'_>,
        archive: &Artifact,
    ) -> Result<Receipt, PublishError> {
        let backup = backup_bundle(archive.bytes())?;
        submission.claim_with_evidence(SubmissionEvidence::BackupComponents(backup.components))?;
        let mut pre_create = backup.manifest.clone();
        if let Some(obj) = pre_create.as_object_mut() {
            obj.remove("name");
        }
        let reply = self
            .call("/backup/pre_create", &[], Some(&pre_create))
            .await?;
        let grant = &reply["result"];
        let receipt = Receipt {
            remote_id: publication_id(grant)
                .or_else(|| identifier(&grant["backup_sn"]))
                .ok_or_else(|| protocol("DD backup grant omitted its resource identity"))?,
        };
        submission.remember(&receipt)?;
        for (group, bytes) in backup.groups {
            if let Some(raw) = grant[group]
                .get("u_url")
                .filter(|value| !value.is_null() && value.as_str() != Some(""))
            {
                self.put(self.storage(raw)?, bytes).await?;
            }
        }
        submission.mark_finalizing()?;
        self.call(
            "/backup/finish_create",
            &[],
            Some(&json!({"sn": receipt.remote_id})),
        )
        .await?;
        if let Some(name) = backup.manifest["name"].as_str().filter(|s| !s.is_empty())
            && self
                .call(
                    "/backup/modify_name",
                    &[],
                    Some(&json!({"sn": receipt.remote_id, "name": name})),
                )
                .await
                .is_err()
        {
            // Verify the completed upload independently of the separate label request.
            let original = backup_projection(&backup.manifest)
                .ok_or_else(|| protocol("missing DD backup projection"))?;
            submission.remember_backup_rename_failure(&http::fingerprint(&original["groups"]))?;
            return Err(PublishError::Pending(
                "DD backup was created; its rename was not acknowledged".into(),
            ));
        }
        Ok(receipt)
    }
}

impl<S: DdSigner> PublishPlatform for Dd<S> {
    fn id(&self) -> PlatformId {
        PlatformId::Dd
    }

    fn binding(&self) -> &str {
        &self.binding
    }

    fn validate(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError> {
        if !positive(&request.target.project) {
            return Err(input("DD requires a positive game type"));
        }
        let update = request.action == Action::Update;
        if update != request.target.id.is_some() {
            return Err(input(
                "DD update requires target.id; omit target.id when creating",
            ));
        }
        let resource = request.target.resource;
        let metadata = &request.metadata;
        match resource {
            Resource::Backup => {
                if request.action != Action::Upload {
                    return Err(input("DD backup publishing requires a new backup upload"));
                }
                let bundle = backup_bundle(
                    artifact
                        .ok_or_else(|| input("missing DD backup artifact"))?
                        .bytes(),
                )?;
                if !matches_game(&bundle.manifest, &request.target.project) {
                    return Err(input("DD backup manifest differs from selected game type"));
                }
            }
            Resource::Plugin => {
                if let Some(artifact) = artifact {
                    archive::check(artifact)?;
                } else if !update {
                    return Err(input("DD plugin create requires an archive"));
                }
                let fields = Fields::new("DD add-on metadata", metadata);
                let fields = if update {
                    fields.field(
                        "name",
                        metadata.get("name"),
                        None,
                        "non-blank string",
                        non_blank,
                    )
                } else {
                    fields.required("name", "non-blank string", non_blank)
                };
                let nested = &metadata["latest_version"];
                fields
                    .field(
                        "version",
                        metadata.get("version"),
                        None,
                        "non-blank string",
                        non_blank,
                    )
                    .field(
                        "latest_version",
                        metadata.get("latest_version"),
                        None,
                        "object",
                        Value::is_object,
                    )
                    .field(
                        "latest_version.version",
                        nested.get("version"),
                        None,
                        "non-blank string",
                        non_blank,
                    )
                    .rule(
                        update
                            || metadata.get("version").is_some()
                            || nested.get("version").is_some(),
                        "set version or latest_version.version",
                    )
                    .rule(
                        metadata.get("sn").is_none(),
                        "sn must not be set in metadata; use target.id with action update",
                    )
                    .finish()?;
                for v in [metadata.get("release_type"), nested.get("release_type")]
                    .into_iter()
                    .flatten()
                {
                    release_type(v)?;
                }
            }
            Resource::WeakAura => {
                if !update || artifact.is_some() {
                    wa_code(
                        artifact
                            .ok_or_else(|| input("DD string create requires a text artifact"))?,
                    )?;
                }
                if !update && !non_blank(&metadata["name"]) {
                    return Err(input("DD string create requires name"));
                }
                wa_version(&metadata["version"], request.action)?;
            }
            Resource::Share => {
                if artifact.is_some() || request.action == Action::Upload {
                    return Err(input("DD shares use backup_sn with create or update"));
                }
                let mut fields = object(metadata)?.clone();
                share::validate_share_patch(&fields, &request.target.project)?;
                validate_share_fields(&fields, !update)?;
                share_selections(&mut fields)?;
                if let Some(paid) = fields.get("need_buy") {
                    share_price_flag(paid)?;
                }
            }
            Resource::Project => return Err(input("unsupported DD resource")),
        }
        if resource != Resource::Backup {
            let fields = object(metadata)?;
            if fields.contains_key("sn") || fields.contains_key("share_sn") {
                return Err(input("set DD resource identity with target.id"));
            }
            validate_dd_local_images(resource, fields)?;
            if update && fields.is_empty() && artifact.is_none() {
                return Err(input("DD update requires metadata or an artifact"));
            }
        }
        Ok(vec![
            "DD author authorization and request signer".into(),
            "access to the original game and resource".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, artifact: Option<&Artifact>) -> Option<String> {
        if request.target.resource == Resource::Backup {
            let projection = backup_projection(&backup_bundle(artifact?.bytes()).ok()?.manifest)?;
            return Some(http::fingerprint(if projection["name"] == "" {
                &projection["groups"]
            } else {
                &projection
            }));
        }
        let mut fields = object(&request.metadata).ok()?.clone();
        for key in ["logo_file", "detail_img_files", "display_img_files"] {
            fields.remove(key);
        }
        let mut selections = None;
        match request.target.resource {
            Resource::Plugin => {
                project_latest(&mut fields);
                if let Some(v) = fields.get_mut("release_type") {
                    *v = json!(release_type(v).ok()?);
                }
                for key in ["vip_levels", "second_category_ids"] {
                    if let Some(v) = fields.get_mut(key)
                        && v.is_null()
                    {
                        *v = json!([]);
                    }
                }
                fields.remove("detail_url");
                if (request.action != Action::Update || artifact.is_some())
                    && let Some(identity) = metadata_projection(&json!(fields))
                {
                    return Some(http::fingerprint(&identity));
                }
            }
            Resource::WeakAura => {
                if request.action == Action::Upload
                    && let Some(identity) = metadata_projection(&request.metadata)
                {
                    return Some(http::fingerprint(&identity));
                }
                if let Some(v) = fields.get_mut("version") {
                    *v = json!(wa_version(v, request.action).ok()?);
                }
                if artifact.is_some_and(|a| !a.bytes().starts_with(b"!WA:2!")) {
                    for key in ["parse_wa_id", "parse_wa_uid"] {
                        if fields.contains_key(key) {
                            fields.insert(key.into(), json!(""));
                        }
                    }
                }
            }
            Resource::Share => {
                if request.target.project != "10001" {
                    fields.remove("retail_ui_config");
                }
                selections = Some(share::take_selector_evidence(&mut fields));
                share_selections(&mut fields).ok()?;
                for (key, value) in &mut fields {
                    *value = share::literal_value(key, value)?;
                }
            }
            _ => return None,
        }
        fields.remove("game_type");
        normalize_text_fields(&mut fields);
        let keys = fields.keys().collect::<Vec<_>>();
        let mut evidence = json!({"fields":keys,"hash": http::fingerprint(&json!(fields))});
        if let Some(selectors) = selections {
            evidence["selections"] = json!(selectors);
        }
        Some(evidence.to_string())
    }

    async fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let resource = request.target.resource;
        if resource == Resource::Backup {
            return self
                .submit_backup(
                    submission,
                    artifact.ok_or_else(|| input("missing DD backup artifact"))?,
                )
                .await;
        }
        let sn = request.target.id.as_deref();
        let game = &request.target.project;
        let patch = object(&request.metadata)?;
        let (mut fields, latest_sn) = if let Some(sn) = sn {
            let detail = self.detail(resource, game, sn).await?;
            if !matches_game(&detail, game) {
                let unscoped_share = resource == Resource::Share
                    && detail["game_type"].is_null()
                    && detail["game_types"].is_null();
                if !unscoped_share
                    || !self
                        .author_rows(resource, game)
                        .await?
                        .iter()
                        .any(|row| publication_id(row).as_deref() == Some(sn))
                {
                    return Err(protocol("DD update detail belongs to another game"));
                }
            }
            if detail["is_owner"] == false {
                return Err(PublishError::Rejected(
                    "DD resource belongs to another author".into(),
                ));
            }
            let detail_obj = object(&detail)?;
            let latest_sn = detail_obj
                .get("latest_version")
                .and_then(|v| identifier(&v["sn"]));
            let mut projected = project_writable_detail(resource, detail_obj);
            if resource == Resource::Plugin {
                if !patch.contains_key("second_category_ids") {
                    remove_terminal_category(&mut projected);
                }
                if let Some(latest) = detail_obj.get("latest_version").cloned() {
                    projected.insert("latest_version".into(), latest);
                    project_latest(&mut projected);
                }
            }
            (projected, latest_sn)
        } else {
            (Map::new(), None)
        };
        let prior_version = fields.get("version").cloned();
        let mut share_rebuilt = false;
        if resource == Resource::Share {
            let current = sn.map(|_| fields.clone());
            fields.extend(patch.clone());
            let backup_sn = fields
                .get("backup_sn")
                .and_then(Value::as_str)
                .ok_or_else(|| input("missing DD backup_sn"))?;
            let backup = self.detail(Resource::Backup, game, backup_sn).await?;
            share::build_share_form(
                current.as_ref(),
                &backup,
                patch,
                game.parse().map_err(|_| input("invalid DD game_type"))?,
                &mut fields,
            )?;
            share_rebuilt = ShareFormMode::for_patch(current.as_ref(), patch)
                == ShareFormMode::RebuildFromBackup
                || patch.get("retail_ui_config").is_some_and(Value::is_null);
        } else {
            fields.extend(patch.clone());
        }
        let mut grant = None;
        let mut media_uploads = Vec::new();
        let mut resolved_media_keys = Vec::new();
        if let Some(raw_logo) = fields.remove("logo_file").filter(|v| !v.is_null()) {
            let path = raw_logo
                .as_str()
                .ok_or_else(|| input("DD logo_file must be a file path string"))?;
            let image = http::read_local_image(path)?;
            let (url, download) = self.media_grant(resource, &image).await?;
            fields.insert("logo".into(), json!(download.as_str()));
            media_uploads.push((url, image.mime, image.bytes));
            resolved_media_keys.push("logo");
        }
        for (files_key, urls_key) in [
            ("detail_img_files", "detail_imgs"),
            ("display_img_files", "display_imgs"),
        ] {
            if let Some(raw_files) = fields.remove(files_key).filter(|v| !v.is_null()) {
                let paths = raw_files.as_array().ok_or_else(|| {
                    input(&format!("DD {files_key} must be an array of file paths"))
                })?;
                let mut urls = match fields.get(urls_key) {
                    Some(Value::Array(items)) => items.clone(),
                    Some(Value::Null) | None => Vec::new(),
                    _ => return Err(input(&format!("DD {urls_key} must be an array of URLs"))),
                };
                if urls.len() + paths.len() > 8 {
                    return Err(input(&format!(
                        "DD {urls_key} and {files_key} combined allow at most 8 images"
                    )));
                }
                for item in paths {
                    let path = item.as_str().ok_or_else(|| {
                        input(&format!("DD {files_key} entries must be file path strings"))
                    })?;
                    let image = http::read_local_image(path)?;
                    let (url, download) = self.media_grant(resource, &image).await?;
                    urls.push(json!(download.as_str()));
                    media_uploads.push((url, image.mime, image.bytes));
                }
                if !paths.is_empty() {
                    resolved_media_keys.push(urls_key);
                }
                fields.insert(urls_key.into(), Value::Array(urls));
            }
        }
        match resource {
            Resource::Plugin => {
                project_latest(&mut fields);
                for key in ["second_category_ids", "vip_levels"] {
                    if fields.get(key).is_none_or(Value::is_null) {
                        fields.insert(key.into(), json!([]));
                    }
                }
                let channel = fields
                    .get("release_type")
                    .filter(|v| !v.is_null())
                    .map(release_type)
                    .transpose()?
                    .unwrap_or(1);
                fields.insert("release_type".into(), json!(channel));
                if let Some(artifact) = artifact {
                    let (url, download) = self.plugin_grant(artifact).await?;
                    fields.insert("detail_url".into(), json!(download.as_str()));
                    grant = Some((url, artifact.bytes().to_vec()));
                } else {
                    if !fields.get("detail_url").is_some_and(non_blank)
                        && let Some(sn) = sn
                        && let Some(path) = self
                            .version_archive(
                                sn,
                                game,
                                latest_sn.as_deref(),
                                prior_version.as_ref().and_then(Value::as_str),
                            )
                            .await?
                    {
                        fields.insert("detail_url".into(), json!(path));
                    }
                    if !fields.get("detail_url").is_some_and(non_blank)
                        || !fields.get("version").is_some_and(non_blank)
                    {
                        return Err(PublishError::Pending(
                            "DD has no current archive and version for a metadata edit".into(),
                        ));
                    }
                }
            }
            Resource::WeakAura => {
                if let Some(artifact) = artifact {
                    fields.insert("content".into(), json!(wa_code(artifact)?));
                }
                let version = if let Some(prior) = prior_version {
                    let previous = wa_version(&prior, Action::Update)?;
                    let next = wa_version(&request.metadata["version"], Action::Update)?;
                    if (next.len(), &next) <= (previous.len(), &previous) {
                        return Err(input("DD string version must increase"));
                    }
                    next
                } else if sn.is_some() {
                    return Err(protocol("DD string detail omitted prior version"));
                } else {
                    wa_version(&request.metadata["version"], request.action)?
                };
                fields.insert("version".into(), json!(version));
                fields
                    .entry("category_ids")
                    .or_insert_with(|| json!(["ui_original"]));
                fields
                    .entry("file_install_path")
                    .or_insert_with(|| json!("Interface/Addons"));
                let wa = fields
                    .get("content")
                    .and_then(Value::as_str)
                    .ok_or_else(|| protocol("DD string content missing"))?
                    .starts_with("!WA:2!");
                for key in ["parse_wa_id", "parse_wa_uid"] {
                    if wa {
                        fields.entry(key).or_insert_with(|| json!(""));
                    } else {
                        fields.insert(key.into(), json!(""));
                    }
                }
            }
            Resource::Share => {
                fields.remove("game_type");
            }
            _ => return Err(input("unsupported DD resource")),
        }
        if resource != Resource::Share {
            fields.insert(
                "game_type".into(),
                json!(
                    game.parse::<u64>()
                        .map_err(|_| input("invalid DD game type"))?
                ),
            );
        }
        fields.remove("sn");
        if let Some(id) = sn {
            fields.insert(
                if resource == Resource::Share {
                    "share_sn"
                } else {
                    "sn"
                }
                .into(),
                json!(id),
            );
        }
        let planned_evidence = submission.operation().evidence.as_deref();
        let resolved_evidence = if share_rebuilt
            || (!resolved_media_keys.is_empty() && planned_evidence.is_some())
        {
            Some(resolve_submission_evidence(
                resource,
                request.action,
                planned_evidence,
                &fields,
                &resolved_media_keys,
                share_rebuilt,
            )?)
        } else {
            None
        };
        let baseline = if sn.is_none() {
            let ids = self
                .author_rows(resource, game)
                .await?
                .iter()
                .map(resource_id)
                .collect::<Result<Vec<_>, _>>()?;
            Some(ids)
        } else {
            None
        };
        if let Some(evidence) = &resolved_evidence {
            submission.claim_with_evidence(SubmissionEvidence::Resolved {
                baseline: baseline.clone(),
                evidence: evidence.clone(),
            })?;
        } else if let Some(ids) = &baseline {
            submission.claim_with_evidence(SubmissionEvidence::Baseline(ids.clone()))?;
        } else {
            submission.claim()?;
        }
        if let Some((url, bytes)) = grant {
            self.put(url, bytes).await?;
        }
        for (url, mime, bytes) in media_uploads {
            self.put_with_mime(url, mime, bytes).await?;
        }
        if let Some(id) = sn {
            submission.remember(&Receipt {
                remote_id: id.into(),
            })?;
        }
        submission.mark_finalizing()?;
        let verb = if sn.is_some() { "modify" } else { "create" };
        let path = format!("/{}/{verb}", resource_path(resource)?);
        let result = self.call(&path, &[], Some(&Value::Object(fields))).await?;
        let returned = publication_id(&result["result"]);
        if sn
            .zip(returned.as_deref())
            .is_some_and(|(expected, actual)| expected != actual)
        {
            return Err(protocol("DD returned a different target identity"));
        }
        if let Some(id) = returned.or_else(|| sn.map(str::to_owned)) {
            if baseline.as_ref().is_some_and(|ids| ids.contains(&id)) {
                return Err(protocol("DD create returned an existing author record"));
            }
            return Ok(Receipt { remote_id: id });
        }
        if let Some(ids) = baseline {
            let mut operation = submission.operation().clone();
            operation.finalizing = true;
            if resolved_evidence.is_some() {
                operation.evidence = resolved_evidence;
            }
            if let Some(receipt) = self.correlate(&operation, &ids).await? {
                return Ok(receipt);
            }
        }
        Err(PublishError::Pending(
            "DD acknowledged submission; waiting for a unique matching author record".into(),
        ))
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
        if let Some(receipt) = receipt {
            return self
                .verify_with_diagnostic(operation, &receipt.remote_id, None)
                .await;
        }
        if operation.finalizing
            && let Some(ids) = &operation.baseline
        {
            return self.correlate_with_diagnostic(operation, ids).await;
        }
        Ok(ReadbackOutcome::pending(ProblemDetail::pending_visibility(
            DiagnosticStage::Readback,
            "DD operation has no saved receipt or finalized baseline",
        )))
    }

    async fn preflight_online(
        &self,
        request: &PublishRequest,
        _artifact: Option<&Artifact>,
    ) -> Result<PreflightReport, PublishError> {
        let mut checks = Vec::new();
        let mut ok = true;
        let games = self.call("/game_type/list", &[], None).await?;
        let catalog = items(&games["result"])?;
        let game_id = request.target.project.parse::<u64>().ok();
        let game_found =
            game_id.is_some_and(|id| catalog.iter().any(|row| game_type(row) == Some(id)));
        checks.push(PreflightCheck {
            name: "dd_game_catalog".into(),
            ok: game_found,
            detail: if game_found {
                format!(
                    "DD game_type {} is present in live catalog",
                    request.target.project
                )
            } else {
                format!(
                    "DD game_type {} was not found in /game_type/list",
                    request.target.project
                )
            },
        });
        ok &= game_found;

        let mut current = None;
        if let Some(sn) = request.target.id.as_deref() {
            let detail = self
                .detail(request.target.resource, &request.target.project, sn)
                .await?;
            let owner_ok = detail["is_owner"] != false;
            let game_ok = matches_game(&detail, &request.target.project)
                || (request.target.resource == Resource::Share
                    && detail["game_type"].is_null()
                    && detail["game_types"].is_null());
            checks.push(PreflightCheck {
                name: "dd_target_ownership".into(),
                ok: owner_ok && game_ok,
                detail: if owner_ok && game_ok {
                    format!(
                        "DD target {sn} is readable and owned for game {}",
                        request.target.project
                    )
                } else if !owner_ok {
                    format!("DD target {sn} belongs to another author")
                } else {
                    format!("DD target {sn} belongs to another game_type")
                },
            });
            ok &= owner_ok && game_ok;
            current = Some(detail);
        }
        if request.target.resource == Resource::Share {
            let current = current.as_ref().and_then(Value::as_object);
            let patch = object(&request.metadata)?;
            let mut fields = current
                .map(|v| project_writable_detail(Resource::Share, v))
                .unwrap_or_default();
            fields.extend(patch.clone());
            let sn = fields
                .get("backup_sn")
                .and_then(Value::as_str)
                .ok_or_else(|| input("missing DD backup_sn"))?;
            let (backup_check, form) = match self
                .detail(Resource::Backup, &request.target.project, sn)
                .await
            {
                Ok(backup) => {
                    let game_ok = matches_game(&backup, &request.target.project);
                    let owned = match backup["is_owner"].as_bool() {
                        Some(owned) => owned,
                        None => self
                            .backup_rows()
                            .await?
                            .iter()
                            .any(|row| identifier(&row["sn"]).as_deref() == Some(sn)),
                    };
                    let check = PreflightCheck {
                        name: "dd_share_backup".into(),
                        ok: game_ok && owned,
                        detail: format!(
                            "DD backup {sn}: owned={owned}, matches target game={game_ok}"
                        ),
                    };
                    let form = share::build_share_form(
                        current,
                        &backup,
                        patch,
                        game_id.ok_or_else(|| input("invalid DD game type"))?,
                        &mut fields,
                    );
                    (check, form)
                }
                Err(error @ (PublishError::Rejected(_) | PublishError::Protocol(_))) => (
                    PreflightCheck {
                        name: "dd_share_backup".into(),
                        ok: false,
                        detail: error.to_string(),
                    },
                    Err(input("DD share form requires a readable backup detail")),
                ),
                Err(error) => return Err(error),
            };
            ok &= backup_check.ok && form.is_ok();
            checks.push(backup_check);
            checks.push(PreflightCheck {
                name: "dd_share_form".into(),
                ok: form.is_ok(),
                detail: form.map_or_else(
                    |e| e.to_string(),
                    |()| "DD share form validated against backup detail".into(),
                ),
            });
        } else if current.is_none() {
            let rows = self
                .author_rows(request.target.resource, &request.target.project)
                .await?;
            checks.push(PreflightCheck {
                name: "dd_author_list".into(),
                ok: true,
                detail: format!(
                    "DD {} author list readable ({} item(s))",
                    request.target.resource,
                    rows.len()
                ),
            });
        }
        Ok(PreflightReport {
            platform: PlatformId::Dd,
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
        let game_types = self.call("/game_type/list", &[], None).await?;
        let game_versions = if let Some(game) = project {
            let versions = self
                .call("/game_versions/list", &[("game_type", game)], None)
                .await?;
            http::scrub_json(&json!({
                "game_types": game_types["result"],
                "game_versions": versions["result"],
            }))
        } else {
            http::scrub_json(&json!({
                "game_types": game_types["result"],
            }))
        };
        let categories = match resource {
            Some(Resource::WeakAura) => {
                let cats = self.call("/wa/categories", &[], None).await?;
                http::scrub_json(&cats["result"])
            }
            Some(Resource::Backup | Resource::Share) => Value::Null,
            _ => {
                let cats = self.call("/addon/category", &[], None).await?;
                http::scrub_json(&cats["result"])
            }
        };
        let items = match resource.unwrap_or(Resource::Plugin) {
            Resource::Backup => self
                .backup_rows()
                .await?
                .into_iter()
                .map(|row| http::scrub_json(&row))
                .collect(),
            other @ (Resource::Plugin | Resource::WeakAura | Resource::Share) => {
                if let Some(game) = project {
                    self.author_rows(other, game)
                        .await?
                        .into_iter()
                        .map(|row| http::scrub_json(&row))
                        .collect()
                } else {
                    Vec::new()
                }
            }
            Resource::Project => return Err(input("unsupported DD resource")),
        };
        Ok(CatalogReport {
            platform: PlatformId::Dd,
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
                "DD sweeper requires prefix starting with '{E2E_SWEEP_PREFIX}'"
            )));
        }
        let mut matched = Vec::new();
        let mut deleted = Vec::new();
        let mut failed = Vec::new();

        let games = self.call("/game_type/list", &[], None).await?;
        let mut game_types = BTreeSet::new();
        for row in items(&games["result"])? {
            if let Some(id) = game_type(row) {
                game_types.insert(id.to_string());
            }
        }
        if game_types.is_empty() {
            game_types.insert("10001".into());
        }
        // Delete Shares before Backups so backup reference checks pass.
        for game in &game_types {
            for (resource, label_keys) in [
                (Resource::Share, ["title", "name"]),
                (Resource::WeakAura, ["name", "title"]),
                (Resource::Plugin, ["name", "title"]),
            ] {
                let rows = match self.author_rows(resource, game).await {
                    Ok(rows) => rows,
                    Err(_) => continue,
                };
                for row in rows {
                    let label = label_keys
                        .iter()
                        .find_map(|key| row[*key].as_str())
                        .unwrap_or("");
                    if !label.starts_with(prefix) {
                        continue;
                    }
                    if let Ok(remote_id) = resource_id(&row) {
                        matched.push(SweepCandidate {
                            resource,
                            project: game.clone(),
                            remote_id,
                            label: label.to_owned(),
                        });
                    }
                }
            }
        }
        for row in self.backup_rows().await? {
            let label = row["name"].as_str().unwrap_or("");
            if !label.starts_with(prefix) {
                continue;
            }
            if let Some(remote_id) = identifier(&row["sn"]) {
                let project = game_type(&row)
                    .map(|g| g.to_string())
                    .unwrap_or_else(|| "10001".into());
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
                let path = match resource_path(candidate.resource) {
                    Ok(path) => format!("/{path}/delete"),
                    Err(error) => {
                        failed.push(SweepFailure {
                            candidate: candidate.clone(),
                            reason: error.to_string(),
                        });
                        continue;
                    }
                };
                match self
                    .call(&path, &[], Some(&json!({"sn": candidate.remote_id})))
                    .await
                {
                    Ok(_) => {
                        let gone = match candidate.resource {
                            Resource::Backup => {
                                let in_list = self
                                    .backup_rows()
                                    .await
                                    .map(|rows| {
                                        rows.iter().any(|r| {
                                            identifier(&r["sn"]).as_deref()
                                                == Some(candidate.remote_id.as_str())
                                        })
                                    })
                                    .unwrap_or(true);
                                !in_list
                            }
                            other => self
                                .author_rows(other, &candidate.project)
                                .await
                                .map(|rows| {
                                    !rows.iter().any(|r| {
                                        resource_id(r).ok().as_deref()
                                            == Some(candidate.remote_id.as_str())
                                    })
                                })
                                .unwrap_or(false),
                        };
                        if gone {
                            deleted.push(candidate.clone());
                        } else {
                            failed.push(SweepFailure {
                                candidate: candidate.clone(),
                                reason: "resource remained visible after delete call".into(),
                            });
                        }
                    }
                    Err(error) => failed.push(SweepFailure {
                        candidate: candidate.clone(),
                        reason: error.to_string(),
                    }),
                }
            }
        }
        Ok(SweepReport {
            platform: PlatformId::Dd,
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
        let rows = self
            .author_rows(operation.target.resource, &operation.target.project)
            .await?;
        if !rows
            .iter()
            .any(|r| resource_id(r).ok().as_deref() == Some(&receipt.remote_id))
        {
            return Err(protocol(
                "DD resource is absent from the complete owned list",
            ));
        }
        if operation.target.resource == Resource::Backup {
            if operation.state == crate::State::Unknown {
                // The label may still differ. Prove the finished backup itself before deleting it.
                let detail = self
                    .detail(
                        Resource::Backup,
                        &operation.target.project,
                        &receipt.remote_id,
                    )
                    .await?;
                if !operation.finalizing
                    || !matches_game(&detail, &operation.target.project)
                    || !backup_components_match(&detail, operation.backup_components.as_ref())
                    || !backup_projection(&detail).is_some_and(|p| {
                        operation.backup_rename_unconfirmed.as_ref()
                            == Some(&http::fingerprint(&p["groups"]))
                    })
                {
                    return Err(PublishError::Pending(
                        "DD backup content awaits readback".into(),
                    ));
                }
            }
            self.backup_references(&receipt.remote_id, &rows).await?;
        }
        Ok(())
    }

    async fn delete(&self, deletion: &Deletion<'_>) -> Result<(), PublishError> {
        let path = format!(
            "/{}/delete",
            resource_path(deletion.operation().target.resource)?
        );
        self.call(
            &path,
            &[],
            Some(&json!({"sn":deletion.receipt().remote_id})),
        )
        .await?;
        Ok(())
    }

    async fn readback_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<Readback, PublishError> {
        let rows = self
            .author_rows(operation.target.resource, &operation.target.project)
            .await?;
        let present = rows
            .iter()
            .any(|r| resource_id(r).ok().as_deref() == Some(&receipt.remote_id));
        if present {
            return Ok(Readback::Pending);
        }
        // Live DD keeps `/backup/detail` readable as an immutable snapshot after `/backup/delete`;
        // complete `/backup/list` absence (validated by `backup_rows()` total/uniqueness checks)
        // is DD's authoritative deletion proof.
        Ok(Readback::Deleted)
    }
}

fn wa_code(artifact: &Artifact) -> Result<&str, PublishError> {
    std::str::from_utf8(artifact.bytes())
        .ok()
        .filter(|text| !text.trim().is_empty() && !text.contains('\0'))
        .ok_or_else(|| input("expected non-empty UTF-8 DD import text"))
}

fn wa_version(v: &Value, action: Action) -> Result<String, PublishError> {
    let s = v
        .as_str()
        .ok_or_else(|| input("DD string version requires decimal digits"))?;
    // Old upload requests used e.g. "1.0" for the integer 1.
    let s = if action == Action::Upload {
        s.strip_suffix(".0").unwrap_or(s)
    } else {
        s
    };
    if s.is_empty() || s.len() > 80 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(input("DD string version requires 1 to 80 decimal digits"));
    }
    let digits = s.trim_start_matches('0');
    Ok(if digits.is_empty() { "0" } else { digits }.into())
}

fn resource_path(resource: Resource) -> Result<&'static str, PublishError> {
    match resource {
        Resource::Plugin => Ok("addon"),
        Resource::WeakAura => Ok("wa"),
        Resource::Share => Ok("share"),
        Resource::Backup => Ok("backup"),
        Resource::Project => Err(input("unsupported DD resource")),
    }
}

fn object(value: &Value) -> Result<&Map<String, Value>, PublishError> {
    value
        .as_object()
        .ok_or_else(|| input("DD metadata must be an object"))
}

fn project_latest(fields: &mut Map<String, Value>) {
    if let Some(Value::Object(latest)) = fields.remove("latest_version") {
        for (key, form_key) in [
            ("file_path", "detail_url"),
            ("version", "version"),
            ("game_versions", "game_versions"),
            ("release_type", "release_type"),
        ] {
            if let Some(v) = latest.get(key).filter(|v| {
                !v.is_null()
                    && !(matches!(key, "file_path" | "version")
                        && v.as_str().is_some_and(|s| s.trim().is_empty()))
            }) {
                fields.insert(form_key.into(), v.clone());
            }
        }
    }
}

fn release_type(v: &Value) -> Result<u64, PublishError> {
    match v.as_str() {
        Some("release" | "stable" | "1") => Ok(1),
        Some("beta" | "2") => Ok(2),
        Some("alpha" | "3") => Ok(3),
        _ => v
            .as_u64()
            .filter(|n| (1..=3).contains(n))
            .ok_or_else(|| input("DD release_type must be 1, 2, 3, release, beta or alpha")),
    }
}

fn share_price_flag(v: &Value) -> Result<u64, PublishError> {
    v.as_bool()
        .map(u64::from)
        .or_else(|| v.as_u64().filter(|n| *n <= 1))
        .or_else(|| match v.as_str() {
            Some("0") => Some(0),
            Some("1") => Some(1),
            _ => None,
        })
        .ok_or_else(|| input("DD share need_buy requires 0 or 1"))
}

fn validate_dd_local_images(
    resource: Resource,
    fields: &Map<String, Value>,
) -> Result<(), PublishError> {
    if let Some(logo_file) = fields.get("logo_file").filter(|v| !v.is_null()) {
        if resource != Resource::Plugin {
            return Err(input("DD logo_file is supported only for resource plugin"));
        }
        if fields.get("logo").is_some_and(non_blank) {
            return Err(input("DD metadata must not set both logo and logo_file"));
        }
        let path = logo_file
            .as_str()
            .ok_or_else(|| input("DD logo_file must be a file path string"))?;
        http::read_local_image(path)?;
    }
    for (files_key, urls_key) in [
        ("detail_img_files", "detail_imgs"),
        ("display_img_files", "display_imgs"),
    ] {
        if let Some(raw_files) = fields.get(files_key).filter(|v| !v.is_null()) {
            let paths = raw_files
                .as_array()
                .ok_or_else(|| input(&format!("DD {files_key} must be an array of file paths")))?;
            let existing = match fields.get(urls_key) {
                Some(Value::Array(items)) => items.len(),
                Some(Value::Null) | None => 0,
                _ => return Err(input(&format!("DD {urls_key} must be an array of URLs"))),
            };
            if existing + paths.len() > 8 {
                return Err(input(&format!(
                    "DD {urls_key} and {files_key} combined allow at most 8 images"
                )));
            }
            for item in paths {
                let path = item.as_str().ok_or_else(|| {
                    input(&format!("DD {files_key} entries must be file path strings"))
                })?;
                http::read_local_image(path)?;
            }
        }
    }
    Ok(())
}

fn validate_share_fields(fields: &Map<String, Value>, required: bool) -> Result<(), PublishError> {
    for key in ["backup_sn", "title", "brief_desc", "desc"] {
        if (required || fields.contains_key(key)) && !fields.get(key).is_some_and(non_blank) {
            return Err(input(&format!("DD share requires {key}")));
        }
    }
    let has_urls = fields.contains_key("display_imgs");
    let has_files = fields.contains_key("display_img_files");
    if required || has_urls || has_files {
        let urls = match fields.get("display_imgs") {
            Some(Value::Array(v)) if v.iter().all(non_blank) => v.len(),
            Some(Value::Null) | None => 0,
            _ => return Err(input("DD share requires one to eight display_imgs")),
        };
        let files = match fields.get("display_img_files") {
            Some(Value::Array(v)) if v.iter().all(non_blank) => v.len(),
            Some(Value::Null) | None => 0,
            _ => {
                return Err(input(
                    "DD share display_img_files must be file path strings",
                ));
            }
        };
        if !(1..=8).contains(&(urls + files)) {
            return Err(input(
                "DD share requires one to eight display_imgs or display_img_files",
            ));
        }
    }
    Ok(())
}

fn share_form(fields: &mut Map<String, Value>) -> Result<(), PublishError> {
    validate_share_fields(fields, true)?;
    let paid = fields
        .get("need_buy")
        .filter(|v| !v.is_null())
        .map(share_price_flag)
        .transpose()?
        .unwrap_or(0);
    fields.insert("need_buy".into(), json!(paid));
    for (key, default) in [
        ("channel_id", json!("")),
        ("channel_type", json!("")),
        ("room_id", json!("")),
        ("update_desc", json!("")),
        ("scope", json!("public")),
        ("price_fen", json!(0)),
        ("buy_life_type", json!("seven_day")),
        ("vip_levels", json!([])),
        ("jump_room", json!(false)),
        ("sync_room", json!(false)),
        ("need_anchor_vip", json!(false)),
        ("with_associate", json!(false)),
    ] {
        if fields.get(key).is_none_or(Value::is_null) {
            fields.insert(key.into(), default);
        }
    }
    for key in SHARE_GROUPS.into_iter().chain(["wtf"]) {
        fields.entry(key).or_insert_with(|| json!({}));
    }
    share_selections(fields)?;
    if share::selected_account(&fields["wtf"]).is_none()
        && ["known_wa", "unknown_wa"].iter().any(|g| {
            fields[*g]["items"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        })
    {
        return Err(input("DD WA selection requires one WTF account"));
    }
    Ok(())
}

fn share_selections(fields: &mut Map<String, Value>) -> Result<(), PublishError> {
    for key in SHARE_GROUPS.into_iter().chain(["wtf"]) {
        let Some(v) = fields.get_mut(key) else {
            continue;
        };
        let projection = if key == "wtf" {
            normalize_share_wtf(v)
        } else {
            normalize_share_group(v)
        }
        .ok_or_else(|| input(&format!("invalid DD share {key} selection")))?;
        if let (Some(obj), Value::Object(normalized)) = (v.as_object_mut(), &projection) {
            obj.extend(normalized.clone());
        } else {
            *v = projection;
        }
    }
    if fields.get("retail_ui_config").is_some_and(Value::is_null) {
        fields.remove("retail_ui_config");
    } else if fields
        .get("retail_ui_config")
        .is_some_and(|v| !v.is_object())
    {
        return Err(input("invalid retail_ui_config selection"));
    }
    Ok(())
}

fn matches_game(v: &Value, game: &str) -> bool {
    let Ok(game) = game.parse::<u64>() else {
        return false;
    };
    number(&v["game_type"]) == Some(game)
        || v["game_types"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|v| number(v) == Some(game) || number(&v["game_type"]) == Some(game))
        })
}

fn remove_terminal_category(fields: &mut Map<String, Value>) -> bool {
    if let Some(categories) = fields
        .get_mut("second_category_ids")
        .and_then(Value::as_array_mut)
        && categories.last().and_then(number) == Some(999)
    {
        categories.pop();
        return true;
    }
    false
}

fn project_writable_detail(resource: Resource, detail: &Map<String, Value>) -> Map<String, Value> {
    let allowlist = match resource {
        Resource::Plugin => DD_PLUGIN_WRITABLE_FIELDS,
        Resource::WeakAura => DD_WA_WRITABLE_FIELDS,
        Resource::Share => DD_SHARE_WRITABLE_FIELDS,
        Resource::Backup | Resource::Project => &[],
    };
    let mut out = Map::new();
    for &key in allowlist {
        if let Some(value) = detail.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    out
}

fn normalize_text_fields(fields: &mut Map<String, Value>) {
    for value in fields.values_mut() {
        if let Value::String(text) = value
            && text.contains('\r')
        {
            *text = http::normalize_newlines(text);
        }
    }
}

fn resolve_submission_evidence(
    resource: Resource,
    action: Action,
    planned: Option<&str>,
    fields: &Map<String, Value>,
    extra_fields: &[&str],
    include_share_selections: bool,
) -> Result<String, PublishError> {
    let raw = planned.ok_or_else(|| input("missing DD submission evidence"))?;
    let mut saved: Value = if raw.starts_with('{') {
        serde_json::from_str(raw).map_err(|_| input("invalid DD submission evidence"))?
    } else {
        json!({"identity": raw, "fields": []})
    };
    let mut keys = BTreeSet::new();
    for k in saved["fields"]
        .as_array()
        .ok_or_else(|| input("missing DD evidence literal fields"))?
    {
        let name = k
            .as_str()
            .ok_or_else(|| input("invalid DD evidence field"))?;
        keys.insert(name.to_owned());
    }
    for &extra in extra_fields {
        keys.insert(extra.to_owned());
    }
    let mut literal = Map::new();
    for name in &keys {
        let value = match (resource, name.as_str()) {
            (Resource::Plugin, "vip_levels" | "second_category_ids") => match fields.get(name) {
                None | Some(Value::Null) => Some(json!([])),
                Some(v) => Some(v.clone()),
            },
            (Resource::Plugin, "release_type") => fields
                .get(name)
                .filter(|v| !v.is_null())
                .and_then(|v| release_type(v).ok())
                .map(|v| json!(v)),
            (Resource::WeakAura, "version") => fields
                .get(name)
                .and_then(|v| wa_version(v, action).ok())
                .map(Value::String),
            (Resource::Share, key) => fields.get(name).and_then(|v| share::literal_value(key, v)),
            _ => fields.get(name).cloned(),
        }
        .ok_or_else(|| input(&format!("missing DD evidence field {name}")))?;
        literal.insert(name.clone(), value);
    }
    normalize_text_fields(&mut literal);
    saved["fields"] = json!(keys.into_iter().collect::<Vec<_>>());
    saved["hash"] = json!(http::fingerprint(&Value::Object(literal)));
    if include_share_selections {
        saved["selections"] = Value::Object(share::resolved_selections(fields)?);
    }
    Ok(saved.to_string())
}

fn matches_identity(op: &Operation, expected: &str, fields: &Value) -> bool {
    let Some(mut identity) = metadata_projection(fields) else {
        return false;
    };
    if http::fingerprint(&identity) == expected {
        return true;
    }
    if op.target.resource == Resource::WeakAura
        && op.action == Action::Upload
        && let Ok(version) = wa_version(&identity["version"], op.action)
    {
        // Legacy journals fingerprinted "1.0", while the DD form now sends "1".
        for spelling in [version.clone(), format!("{version}.0")] {
            identity["version"] = json!(spelling);
            if http::fingerprint(&identity) == expected {
                return true;
            }
        }
    }
    false
}

fn evidence_diff(op: &Operation, fields: &Value) -> Result<(), Vec<String>> {
    let Some(evidence) = op.evidence.as_deref() else {
        return if op.artifact.is_some() {
            Ok(())
        } else {
            Err(vec!["evidence".into()])
        };
    };
    if !evidence.starts_with('{') {
        return if matches_identity(op, evidence, fields) {
            Ok(())
        } else {
            Err(vec!["name".into(), "version".into()])
        };
    }
    let Ok(saved) = serde_json::from_str::<Value>(evidence) else {
        return Err(vec!["evidence".into()]);
    };
    if let Some(expected_identity) = saved.get("identity").and_then(Value::as_str)
        && !matches_identity(op, expected_identity, fields)
    {
        return Err(vec!["name".into(), "version".into()]);
    }
    let Some(keys) = saved["fields"].as_array() else {
        return Err(vec!["evidence".into()]);
    };
    let mut projection = Map::new();
    let mut missing = share::selection_diff(&saved, fields);
    for key in keys {
        let Some(key) = key.as_str() else {
            return Err(vec!["evidence".into()]);
        };
        let normalized = match (op.target.resource, key) {
            (Resource::Plugin, "vip_levels" | "second_category_ids") => match fields.get(key) {
                None | Some(Value::Null) => Some(json!([])),
                Some(v) => Some(v.clone()),
            },
            (Resource::Plugin, "release_type") => fields
                .get(key)
                .filter(|v| !v.is_null())
                .and_then(|v| release_type(v).ok())
                .map(|v| json!(v)),
            _ => {
                let Some(v) = fields.get(key) else {
                    missing.push(key.to_owned());
                    continue;
                };
                match (op.target.resource, key) {
                    (Resource::WeakAura, "version") => {
                        wa_version(v, op.action).ok().map(Value::String)
                    }
                    (Resource::Share, key) => share::literal_value(key, v),
                    _ => Some(v.clone()),
                }
            }
        };
        match normalized {
            Some(v) => {
                projection.insert(key.into(), v);
            }
            None => missing.push(key.to_owned()),
        }
    }
    if !missing.is_empty() {
        return Err(missing);
    }
    // Older journals hashed the exact text returned by DD.
    if saved["hash"] == http::fingerprint(&json!(projection)) {
        return Ok(());
    }
    normalize_text_fields(&mut projection);
    if saved["hash"] == http::fingerprint(&json!(projection))
        || (op.target.resource == Resource::Plugin
            && remove_terminal_category(&mut projection)
            && saved["hash"] == http::fingerprint(&Value::Object(projection)))
    {
        return Ok(());
    }
    let tracked = keys
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    Err(tracked)
}

fn normalize_share_group(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(json!({"items": [], "inner_version": {}}));
    }
    let map = value.as_object()?;
    let items = match map.get("items") {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(Value::Array(items)) => Value::Array(items.clone()),
        _ => return None,
    };
    let inner_version = match map.get("inner_version") {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(Value::Object(inner)) => Value::Object(inner.clone()),
        _ => return None,
    };
    Some(json!({"items": items, "inner_version": inner_version}))
}

fn normalize_share_wtf(value: &Value) -> Option<Value> {
    if value.is_null() {
        return Some(json!({"accounts": []}));
    }
    let map = value.as_object()?;
    let accounts = match map.get("accounts") {
        None | Some(Value::Null) => Value::Array(Vec::new()),
        Some(Value::Array(accounts)) => Value::Array(accounts.clone()),
        _ => return None,
    };
    Some(json!({"accounts": accounts}))
}

fn publication_id(v: &Value) -> Option<String> {
    identifier(&v["sn"])
        .or_else(|| identifier(&v["share_sn"]))
        .or_else(|| identifier(v))
}

fn resource_id(value: &Value) -> Result<String, PublishError> {
    publication_id(value).ok_or_else(|| protocol("DD result omitted its resource identity"))
}

fn game_type(value: &Value) -> Option<u64> {
    number(&value["game_type"])
        .or_else(|| value["game_types"].as_array()?.first().and_then(number))
        .filter(|game| *game > 0)
}

fn total(reply: &Value) -> Result<Option<u64>, PublishError> {
    let mut total = None;
    for object in [reply, &reply["result"]] {
        for key in ["total", "total_count", "count"] {
            if let Some(field) = object.get(key) {
                let value = number(field).ok_or_else(|| protocol("invalid DD pagination total"))?;
                if total.is_some_and(|total| total != value) {
                    return Err(protocol("DD pagination totals disagree"));
                }
                total = Some(value);
            }
        }
    }
    Ok(total)
}

fn items(value: &Value) -> Result<&Vec<Value>, PublishError> {
    value
        .as_array()
        .or_else(|| {
            ["data_list", "list", "rows", "items", "wa_list", "shares"]
                .into_iter()
                .find_map(|key| value[key].as_array())
        })
        .ok_or_else(|| protocol("DD response omitted a recognized list"))
}

fn metadata_projection(value: &Value) -> Option<Value> {
    let name = value["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())?;
    let version = value["latest_version"]
        .get("version")
        .unwrap_or(&value["version"])
        .as_str()
        .filter(|version| !version.trim().is_empty())?;
    Some(json!({"name": name, "version": version}))
}

fn same_query(original: &Url, signed: &Url) -> bool {
    let original: Vec<_> = original.query_pairs().collect();
    original.iter().all(|(key, _)| {
        let mut expected: Vec<_> = original
            .iter()
            .filter(|(candidate, _)| candidate == key)
            .map(|(_, value)| value.as_ref())
            .collect();
        let mut received: Vec<_> = signed
            .query_pairs()
            .filter(|(candidate, _)| candidate == key)
            .map(|(_, value)| value.into_owned())
            .collect();
        expected.sort_unstable();
        received.sort_unstable();
        expected == received
    })
}

fn signed_request(
    http: &Http,
    url: &Url,
    signed: &SignedRequest,
    method: Method,
    session_headers: &[(&str, &str)],
) -> Result<reqwest::RequestBuilder, PublishError> {
    let endpoint = Url::parse(&signed.url).map_err(|_| protocol("invalid DD signed URL"))?;
    if !http::clean_url(&endpoint)
        || endpoint.origin() != url.origin()
        || endpoint.path() != url.path()
        || !same_query(url, &endpoint)
    {
        return Err(protocol(
            "DD signer changed the original endpoint or arguments",
        ));
    }
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("user-agent", "LycheeDev"),
        ("accept", "application/json, text/plain, */*"),
        ("origin", "https://dev.cc.163.com"),
        ("referer", "https://dev.cc.163.com/"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    for (name, value) in signed
        .headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .chain(session_headers.iter().copied())
    {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| protocol("invalid DD signed header"))?;
        if !matches!(
            name.as_str(),
            "user-agent" | "accept" | "origin" | "referer" | "cookie" | "authorization"
        ) && !name.as_str().starts_with("x-")
        {
            return Err(protocol("unexpected DD signed header"));
        }
        let mut value =
            HeaderValue::from_str(value).map_err(|_| protocol("invalid DD signed header value"))?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    Ok(http.client.request(method, endpoint).headers(headers))
}

fn envelope(raw: &http::RawResponse, write: bool) -> Result<Value, PublishError> {
    let media = raw
        .content_type
        .as_deref()
        .and_then(|v| v.split(';').next())
        .map(str::trim)
        .and_then(|media| {
            [
                "text/html",
                "application/json",
                "text/plain",
                "application/octet-stream",
            ]
            .into_iter()
            .find(|known| media.eq_ignore_ascii_case(known))
        })
        .unwrap_or("unknown");
    let parsed = serde_json::from_slice::<Value>(&raw.body).ok();
    let classification = if raw.body.iter().all(u8::is_ascii_whitespace) {
        "empty"
    } else if parsed.is_some() {
        "JSON"
    } else if media.eq_ignore_ascii_case("text/html")
        || raw.body.iter().copied().find(|b| !b.is_ascii_whitespace()) == Some(b'<')
    {
        "HTML"
    } else {
        "non-JSON"
    };
    let diagnostic = || {
        let mut msg = format!(
            "DD HTTP {} ({media}, {classification}, {} bytes)",
            raw.status,
            raw.body.len()
        );
        if let Some(req_id) = &raw.request_id {
            msg.push_str(&format!(" [request_id={req_id}]"));
        }
        if let Some(retry) = &raw.retry_after {
            msg.push_str(&format!(" [retry_after={retry}]"));
        }
        msg
    };
    if matches!(raw.status, 401 | 403) {
        return Err(PublishError::Capability(format!(
            "DD authorization failed: {}",
            diagnostic()
        )));
    }
    let transient = matches!(raw.status, 408 | 425 | 429 | 499 | 500..=599);
    if transient {
        return Err(PublishError::Pending(diagnostic()));
    }
    let Some(reply) = parsed else {
        return Err(if raw.status == 409 {
            PublishError::Pending(diagnostic())
        } else if (400..500).contains(&raw.status) {
            PublishError::Rejected(diagnostic())
        } else if write {
            PublishError::Pending(diagnostic())
        } else {
            protocol(&diagnostic())
        });
    };
    let code = reply["code"]
        .as_i64()
        .or_else(|| reply["code"].as_str()?.parse().ok());
    match code {
        Some(409) => Err(PublishError::Capability(
            "DD rejected request signature".into(),
        )),
        Some(401 | 403) => Err(PublishError::Capability(format!(
            "DD session expired or unauthorized (code {})",
            code.unwrap_or_default()
        ))),
        Some(429 | 500..=599) => Err(PublishError::Pending(format!(
            "DD transient backend error (code {})",
            code.unwrap_or_default()
        ))),
        Some(c) if c != 0 => {
            let fallback = if c == 4 {
                "content rejected"
            } else {
                "request rejected"
            };
            let msg = safe_message(&reply)
                .filter(|msg| {
                    !raw.rotated_cookies
                        .iter()
                        .any(|secret| msg.contains(secret))
                })
                .unwrap_or(fallback);
            Err(PublishError::Rejected(format!("DD code {c}: {msg}")))
        }
        _ if raw.status == 409 => Err(PublishError::Pending(diagnostic())),
        _ if !(200..300).contains(&raw.status) => Err(PublishError::Rejected(diagnostic())),
        Some(_) => Ok(reply),
        None if write => Err(PublishError::Pending(diagnostic())),
        None => Err(protocol("DD response omitted its business code")),
    }
}

fn safe_message(reply: &Value) -> Option<&str> {
    let msg = reply["msg"].as_str()?.trim();
    let lower = msg.to_ascii_lowercase();
    if msg.is_empty()
        || msg.chars().count() > 240
        || msg.chars().any(char::is_control)
        || [
            "user_ip",
            "user_account",
            "ntes_yd_sess",
            "ntes_sess",
            "x-w163-token",
            "://",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        || http::echoes_credential(reply, msg)
    {
        return None;
    }
    Some(msg)
}

/// Handle for a QR code the account holder can scan in the NetEase app.
pub struct DdQrChallenge {
    pub uuid: String,
    pub qr_url: String,
}

/// Session cookie pair captured from NetEase QR confirmation or inline config.
#[derive(Clone, PartialEq, Eq)]
pub struct DdSessionCookie {
    pub name: DdSessionCookieName,
    pub value: String,
}

impl std::fmt::Debug for DdSessionCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DdSessionCookie")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl DdSessionCookie {
    /// Parse an inline config cookie (`NTES_SESS=<val>`, `NTES_YD_SESS=<val>`, or bare `<val>`).
    ///
    /// # Errors
    /// Returns [`PublishError::Input`] if the value is empty or contains invalid cookie octets.
    pub fn parse_config_value(raw: &str) -> Result<Self, PublishError> {
        let trimmed = raw.trim();
        let (name, value) = if let Some(rest) = trimmed.strip_prefix("NTES_SESS=") {
            (DdSessionCookieName::NtesSess, rest)
        } else if let Some(rest) = trimmed.strip_prefix("NTES_YD_SESS=") {
            (DdSessionCookieName::NtesYdSess, rest)
        } else {
            (DdSessionCookieName::NtesYdSess, trimmed)
        };
        if !valid_cookie(value) {
            return Err(input("invalid DD session cookie"));
        }
        Ok(Self {
            name,
            value: value.to_owned(),
        })
    }

    #[must_use]
    pub(super) fn header_value(&self) -> String {
        format!("{}={}", self.name.as_str(), self.value)
    }
}

#[derive(Default)]
struct DdCookieCollector {
    ntes_yd_sess: Option<String>,
    ntes_sess: Option<String>,
    observed_names: BTreeSet<String>,
}

impl DdCookieCollector {
    fn observe_header(&mut self, raw: &str) {
        let mut parts = raw.split(';');
        let Some(pair) = parts.next().map(str::trim) else {
            return;
        };
        let Some((raw_name, raw_value)) = pair.split_once('=') else {
            return;
        };
        let name = raw_name.trim();
        if self.observed_names.len() < 16 && safe_cookie_name(name) {
            self.observed_names.insert(name.to_owned());
        }
        let Some(cookie_name) = DdSessionCookieName::parse(name) else {
            return;
        };
        let value = strip_cookie_quotes(raw_value.trim());
        let expired = parts.any(is_expired_cookie_attribute);
        let slot = match cookie_name {
            DdSessionCookieName::NtesYdSess => &mut self.ntes_yd_sess,
            DdSessionCookieName::NtesSess => &mut self.ntes_sess,
        };
        if expired || !valid_cookie(value) {
            *slot = None;
        } else {
            *slot = Some(value.to_owned());
        }
    }

    fn observe_headers(&mut self, headers: &HeaderMap) {
        for header in headers.get_all(reqwest::header::SET_COOKIE) {
            if let Ok(text) = header.to_str() {
                self.observe_header(text);
            }
        }
    }

    fn selected(&self) -> Option<DdSessionCookie> {
        if let Some(value) = &self.ntes_yd_sess {
            Some(DdSessionCookie {
                name: DdSessionCookieName::NtesYdSess,
                value: value.clone(),
            })
        } else {
            self.ntes_sess.as_ref().map(|value| DdSessionCookie {
                name: DdSessionCookieName::NtesSess,
                value: value.clone(),
            })
        }
    }

    fn missing_error(&self, fallback: &Self) -> String {
        let mut names = BTreeSet::new();
        for name in fallback.observed_names.iter().chain(&self.observed_names) {
            if names.len() >= 16 {
                break;
            }
            names.insert(name.as_str());
        }
        let observed = if names.is_empty() {
            "none".to_owned()
        } else {
            names.into_iter().collect::<Vec<_>>().join(", ")
        };
        format!(
            "DD QR confirmation omitted its session cookie (expected NTES_YD_SESS or NTES_SESS; observed cookies: {observed})"
        )
    }
}

fn strip_cookie_quotes(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value)
}

fn safe_cookie_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn is_expired_cookie_attribute(raw_attr: &str) -> bool {
    let Some((raw_key, raw_value)) = raw_attr.split_once('=') else {
        return false;
    };
    let key = raw_key.trim();
    let value = raw_value.trim();
    if key.eq_ignore_ascii_case("max-age") {
        return value.parse::<i64>().is_ok_and(|secs| secs <= 0);
    }
    if key.eq_ignore_ascii_case("expires") {
        return value
            .split(|c: char| c.is_ascii_whitespace() || matches!(c, '-' | ','))
            .any(|token| {
                token.len() == 4
                    && token.bytes().all(|b| b.is_ascii_digit())
                    && token.parse::<u16>().is_ok_and(|year| year < 2000)
            });
    }
    false
}

/// HTTPS QR challenge, session exchange, and server clock for UIBox.
pub struct DdAuthClient {
    qr: Http,
    api: Http,
}

impl DdAuthClient {
    pub fn new() -> Result<Self, PublishError> {
        Self::with_endpoints(QR_ORIGIN, ORIGIN)
    }

    pub fn with_endpoints(qr_origin: &str, api_origin: &str) -> Result<Self, PublishError> {
        Ok(Self {
            qr: Http::new(qr_origin, "q.reg.163.com")?,
            api: Http::new(api_origin, "uiapi.w.163.com")?,
        })
    }

    /// Start a user-confirmed NetEase login and return the content of its QR code.
    pub async fn start_qr(&self) -> Result<DdQrChallenge, PublishError> {
        let reply = http::send(
            self.qr
                .client
                .get(self.qr.route("/qrcode/getqrcodeid"))
                .query(&[("product", "cc_team")]),
        )
        .await?;
        let bytes = http::bytes(reply, http::MAX_RESPONSE_BYTES).await?;
        // The QR endpoint also wraps the JSON object in a JavaScript callback.
        let start = bytes
            .iter()
            .position(|b| *b == b'{')
            .ok_or_else(|| protocol("invalid DD QR response"))?;
        let end = bytes
            .iter()
            .rposition(|b| *b == b'}')
            .filter(|n| *n >= start)
            .ok_or_else(|| protocol("invalid DD QR response"))?;
        let value: Value = serde_json::from_slice(&bytes[start..=end])
            .map_err(|_| protocol("invalid DD QR response"))?;
        let uuid = required_id(&value["l"]["i"])?;
        let qr_url = format!(
            "{QR_ORIGIN}/qrcode/qrcodeCheckLogin?product=cc_team&params=qrlogin_beac7cff_pc&url=https://cc.163.com/ccaudio/&url2=https://cc.163.com/ccaudio/&uuid={uuid}"
        );
        Ok(DdQrChallenge { uuid, qr_url })
    }

    pub async fn poll_qr(
        &self,
        challenge: &DdQrChallenge,
    ) -> Result<(QrPollState, Option<DdSessionCookie>), PublishError> {
        let req = self
            .qr
            .client
            .get(self.qr.route("/qrcode/qrcodeauth"))
            .query(&[
                ("product", "cc_team"),
                ("client", "pc"),
                ("newQrCode", "1"),
                ("uuid", &challenge.uuid),
            ]);
        let raw_auth = http::raw(req).await?;
        let response = raw_auth.success_json()?;
        let state = match number(&response["retCode"]) {
            Some(408) => QrPollState::Waiting,
            Some(409) => QrPollState::Scanned,
            Some(404 | 406 | 500) => QrPollState::Expired {
                reason: "DD QR challenge expired".into(),
            },
            Some(200) => {
                let mut auth_cookies = DdCookieCollector::default();
                for header in &raw_auth.set_cookie_headers {
                    auth_cookies.observe_header(header);
                }
                let raw = response["crossSetCookieUrl"]
                    .as_str()
                    .ok_or_else(|| protocol("DD QR confirmation omitted the cookie URL"))?;
                let mut url = Url::parse(raw).map_err(|_| protocol("invalid DD QR cookie URL"))?;
                self.check_cookie_url(&mut url)?;
                for (key, value) in [
                    ("product", "cc_team"),
                    ("url", "https://cc.163.com/ccaudio/"),
                    ("url2", "https://cc.163.com/ccaudio/"),
                    ("uuid", &challenge.uuid),
                ] {
                    if !url.query_pairs().any(|(k, _)| k == key) {
                        url.query_pairs_mut().append_pair(key, value);
                    }
                }
                let mut exchange_cookies = DdCookieCollector::default();
                for _ in 0..5 {
                    let reply = http::response(self.qr.client.get(url.clone())).await?;
                    let redirect = reply.status().is_redirection();
                    if !redirect && !reply.status().is_success() {
                        return Err(protocol("DD QR cookie exchange failed"));
                    }
                    exchange_cookies.observe_headers(reply.headers());
                    if let Some(cookie) = exchange_cookies.selected() {
                        return Ok((QrPollState::Confirmed, Some(cookie)));
                    }
                    if !redirect {
                        break;
                    }
                    let location = reply
                        .headers()
                        .get("location")
                        .and_then(|h| h.to_str().ok())
                        .ok_or_else(|| protocol("DD QR redirect omitted location"))?;
                    url = url
                        .join(location)
                        .map_err(|_| protocol("invalid DD QR redirect"))?;
                    self.check_cookie_url(&mut url)?;
                }
                if let Some(cookie) = auth_cookies.selected() {
                    return Ok((QrPollState::Confirmed, Some(cookie)));
                }
                return Err(protocol(&exchange_cookies.missing_error(&auth_cookies)));
            }
            _ => return Err(protocol("unrecognized DD QR status")),
        };
        Ok((state, None))
    }

    fn check_cookie_url(&self, url: &mut Url) -> Result<(), PublishError> {
        if http::clean_url(url) {
            if http::is_loopback(&self.qr.origin) {
                if url.origin() == self.qr.origin.origin() {
                    return Ok(());
                }
            } else if matches!(url.scheme(), "https" | "http")
                && url.port().is_none()
                && url
                    .host_str()
                    .is_some_and(|h| h == "163.com" || h.ends_with(".163.com"))
            {
                return url
                    .set_scheme("https")
                    .map_err(|_| protocol("invalid DD QR cookie scheme"));
            }
        }
        Err(protocol("unexpected DD QR cookie origin"))
    }

    pub(super) async fn server_time(&self) -> Result<u64, PublishError> {
        let raw = http::raw(self.api.client.get(self.api.route("/server/ts"))).await?;
        let data = envelope(&raw, false)?;
        number(&data["result"]["ts"])
            .filter(|t| *t > 0)
            .ok_or_else(|| protocol("DD server clock omitted its timestamp"))
    }

    pub async fn exchange_dflogin(
        &self,
        cookie: &DdSessionCookie,
        signer: &dyn DdSigner,
    ) -> Result<StoredSession, PublishError> {
        let ts = self.server_time().await?;
        self.exchange_at(cookie, signer, ts).await
    }

    pub(super) async fn exchange_at(
        &self,
        cookie: &DdSessionCookie,
        signer: &dyn DdSigner,
        ts: u64,
    ) -> Result<StoredSession, PublishError> {
        if !valid_cookie(&cookie.value) {
            return Err(input("invalid DD session cookie"));
        }
        let url = self.api.route("/login/dflogin");
        let time = ts.to_string();
        let signed = signer.sign_with_session(&url, None, "", &time)?;
        let header = cookie.header_value();
        let req = signed_request(
            &self.api,
            &url,
            &signed,
            Method::GET,
            &[
                ("cookie", &header),
                ("x-w163-token", ""),
                ("x-timestamp", &time),
            ],
        )?;
        let data = envelope(&http::raw(req).await?, false).map_err(|error| match error {
            PublishError::Rejected(_) => PublishError::Rejected("DD rejected the login".into()),
            other => other,
        })?;
        let uid = required_id(&data["result"]["uid"])?;
        let token = data["result"]["token"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && HeaderValue::from_str(s).is_ok())
            .ok_or_else(|| protocol("DD login omitted a usable token"))?;
        Ok(StoredSession::Dd {
            uid,
            ntes_yd_sess: cookie.value.clone(),
            cookie_name: cookie.name,
            token: Some(token.into()),
            token_updated_at: Some(ts),
            dd_root: None,
        })
    }
}

fn valid_cookie(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| matches!(b,0x21|0x23..=0x2b|0x2d..=0x3a|0x3c..=0x5b|0x5d..=0x7e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlanMode, PublishEngine, Run, State, Target};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tempfile::tempdir;

    use crate::fixture::{Response, Server, archive};

    struct TestSigner;

    impl DdSigner for TestSigner {
        fn sign(&self, url: &Url, _body: Option<&[u8]>) -> Result<SignedRequest, PublishError> {
            Ok(SignedRequest {
                url: url.to_string(),
                headers: vec![
                    ("Cookie".into(), "test=session".into()),
                    ("User-Agent".into(), "DD fixture".into()),
                    ("x-w163-token".into(), "test-token".into()),
                ],
            })
        }

        fn sign_with_session(
            &self,
            url: &Url,
            _body: Option<&[u8]>,
            token: &str,
            ts: &str,
        ) -> Result<SignedRequest, PublishError> {
            assert!(!ts.is_empty());
            Ok(SignedRequest {
                url: url.to_string(),
                headers: vec![
                    ("x-w163-token".into(), token.into()),
                    ("x-timestamp".into(), ts.into()),
                ],
            })
        }
    }

    fn request(
        resource: Resource,
        action: Action,
        sn: Option<&str>,
        meta: Value,
    ) -> PublishRequest {
        PublishRequest {
            op_id: "test-dd".into(),
            platform: PlatformId::Dd,
            target: Target {
                project: "10001".into(),
                resource,
                id: sn.map(str::to_owned),
            },
            action,
            metadata: meta,
            artifact: None,
            backup_output: None,
        }
    }

    fn result(v: Value) -> Response {
        Response::json(200, json!({"code":0,"result":v}))
    }

    #[tokio::test]
    async fn dd_envelope_distinguishes_ack_rejection_signature_and_uncertain_writes() {
        let server=Server::start(|req,_|match req.path.as_str() {
            "/legacy"=>Response::json(200,json!({"code":200})),
            "/ok"=>Response::json(200,json!({"code":0,"msg":"ok"})),
            "/moderation"=>Response::json(200,json!({"code":4,"msg":"Content needs review","result":{"user_ip":"192.0.2.9","user_account":"private_user"}})),
            "/private"=>Response::json(200,json!({"code":4,"msg":"error from private_user","user_account":"private_user"})),
            "/signature"=>Response::json(200,json!({"code":409,"msg":"bad signature"})),
            "/invalid"=>Response::json(200,json!({"code":-9,"msg":"Invalid field"})),
            "/unprocessable"=>Response::bytes(422,b"<html>private validation details</html>".to_vec()).header("Content-Type","text/html".into()),
            "/html"=>Response::bytes(502,b"<html>internal details</html>".to_vec()).header("Content-Type","text/html; charset=utf-8".into()),
            "/empty"=>Response::bytes(200,vec![]),
            "/reflected-media"=>Response::bytes(503,vec![]).header("Content-Type","application/opaque-header-value".into()),
            "/rotated"=>Response::json(200,json!({"code":4,"msg":"error for new-session-value"})).header("Set-Cookie","sid=new-session-value; Path=/".into()),
            _=>panic!("unexpected request"),
        }).await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        assert!(matches!(
            dd.call("/legacy", &[], None).await,
            Err(PublishError::Rejected(_))
        ));
        assert!(dd.call("/ok", &[], Some(&json!({}))).await.is_ok());
        assert!(
            matches!(dd.call("/unprocessable", &[], Some(&json!({}))).await,
            Err(PublishError::Rejected(ref s)) if s.contains("422") && s.contains("HTML") && !s.contains("private"))
        );
        let error = dd.call("/reflected-media", &[], None).await.unwrap_err();
        assert!(
            !dd.call("/rotated", &[], None)
                .await
                .unwrap_err()
                .to_string()
                .contains("new-session-value")
        );
        assert!(
            matches!(error, PublishError::Pending(ref s) if !s.contains("opaque-header-value"))
        );
        assert!(
            matches!(dd.call("/moderation",&[],None).await,Err(PublishError::Rejected(ref s)) if s=="DD code 4: Content needs review")
        );
        assert!(
            matches!(dd.call("/private",&[],None).await,Err(PublishError::Rejected(ref s)) if !s.contains("private_user"))
        );
        assert!(
            matches!(dd.call("/invalid",&[],None).await,Err(PublishError::Rejected(ref s)) if s.contains("-9") && s.contains("Invalid field"))
        );
        assert!(
            matches!(dd.call("/signature",&[],Some(&json!({}))).await,Err(PublishError::Capability(ref s)) if s=="DD rejected request signature")
        );
        assert!(
            matches!(dd.call("/html",&[],Some(&json!({}))).await,Err(PublishError::Pending(ref s)) if s.contains("502") && s.contains("text/html") && !s.contains("internal details"))
        );
        assert!(
            matches!(dd.call("/empty",&[],Some(&json!({}))).await,Err(PublishError::Pending(ref s)) if s.contains("200") && s.contains("empty"))
        );
        assert!(
            server
                .calls()
                .iter()
                .all(|r| r.headers["origin"] == "https://dev.cc.163.com"
                    && r.headers["referer"] == "https://dev.cc.163.com/"
                    && r.headers["user-agent"] == "DD fixture")
        );
    }

    #[tokio::test]
    async fn incomplete_game_catalog_blocks_backup_reference_check() {
        let server = Server::start(|req, _| {
            assert_eq!(req.path, "/game_type/list");
            result(json!({"list":[{"game_type":1}],"total":2}))
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        assert!(matches!(
            dd.backup_references("81", &[]).await,
            Err(PublishError::Protocol(_))
        ));
        assert_eq!(server.calls().len(), 1);
    }

    #[tokio::test]
    async fn upload_recovers_a_committed_string_after_transient_business_error() {
        for gateway in [503, 429] {
            let saved = Mutex::new(None::<Value>);
            let server = Server::start(move |r, _| match r.path.split('?').next().unwrap() {
                "/wa/list" => {
                    let mut ids = vec![json!({"sn":"old"})];
                    if saved.lock().unwrap().is_some() {
                        ids.push(json!({"sn":"new"}));
                    }
                    result(json!({"wa_list":ids}))
                }
                "/wa/create" => {
                    let mut b: Value = serde_json::from_slice(&r.body).unwrap();
                    b["sn"] = json!("new");
                    *saved.lock().unwrap() = Some(b);
                    Response::json(gateway, json!({"code":4,"msg":"gateway"}))
                }
                "/wa/detail" => {
                    assert!(r.path.contains("sn=new"));
                    result(saved.lock().unwrap().clone().unwrap())
                }
                path => panic!("unexpected path {path}"),
            })
            .await;
            let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
            let tmp = tempdir().unwrap();
            let engine = PublishEngine::new(&dd, &tmp.path().join("journal"), &[]).unwrap();
            let file = tmp.path().join("aura.txt");
            std::fs::write(&file, "!WA:2!fixture").unwrap();
            let mut req = request(
                Resource::WeakAura,
                Action::Upload,
                None,
                json!({"name":"Fixture","version":"1"}),
            );
            req.artifact = Some(file);
            let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execution")
            };
            assert_eq!(out.operation.state, State::Unknown);
            assert_eq!(out.operation.baseline, Some(vec!["old".into()]));
            let recovered = engine.status(&req.op_id).await.unwrap();
            assert_eq!(recovered.operation.state, State::Verified);
            assert_eq!(recovered.receipt.unwrap().remote_id, "new");
            assert_eq!(server.count("POST", "/wa/create"), 1);
        }
    }

    #[tokio::test]
    async fn dd_missing_plugin_sn_recovers_through_journal_and_review_history() {
        let created = AtomicBool::new(false);
        let listed = Arc::new(AtomicBool::new(false));
        let visible = listed.clone();
        let uploaded = archive();
        let server=Server::start(move |req,base|{
            let path=req.path.split('?').next().unwrap();
            match path {
                "/addon/addon_list"=>{
                    let body:Value=serde_json::from_slice(&req.body).unwrap();
                    assert_eq!(body["origin"],"created");
                    assert_eq!(body["game_type"],10001);
                    let rows=if created.load(Ordering::SeqCst) && visible.load(Ordering::SeqCst) {json!([{"sn":"previous"},{"sn":"new"}])} else {json!([{"sn":"previous"}])};
                    result(rows)
                }
                "/file/upload"=>result(json!({"url":format!("{base}/upload?signed=test"),"d_url":format!("{base}/download")})),
                "/upload"=>{
                    assert_eq!(req.method,"PUT");
                    assert_eq!(req.headers["x-amz-acl"],"public-read");
                    assert_eq!(req.headers["content-type"],ZIP_MIME);
                    assert!(!req.headers.contains_key("cookie") && !req.headers.contains_key("x-w163-token"));
                    assert_eq!(req.body,uploaded);
                    Response::bytes(200,vec![])
                }
                "/addon/create"=>{
                    let body:Value=serde_json::from_slice(&req.body).unwrap();
                    assert_eq!(body["release_type"],1);
                    assert_eq!(body["detail_url"],format!("{base}/download"));
                    assert!(!created.swap(true,Ordering::SeqCst));
                    Response::json(200,json!({"code":0,"msg":"ok"}))
                }
                "/addon/detail_v2"=>{
                    assert!(req.path.contains("sn=new") && req.path.contains("game_type=10001"));
                    result(json!({"sn":"new","name":"Fixture","status":3,"game_types":[200,10001],"latest_version":{"file_path":null,"release_type":null,"version":null}}))
                }
                "/addon/addon_versions"=>{
                    assert!(req.path.contains("sn=new") && req.path.contains("game_type=10001") && req.path.contains("page=1"));
                    result(json!([{"sn":"version-1","version":"1.0","release_type":1}]))
                }
                _=>panic!("unexpected path {path}"),
            }
        }).await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let tmp = tempdir().unwrap();
        let journal = tmp.path().join("journal");
        let mut req = request(
            Resource::Plugin,
            Action::Create,
            None,
            json!({"name":"Fixture","version":"1.0","release_type":"release","vip_levels":[]}),
        );
        let zip = tmp.path().join("file.zip");
        std::fs::write(&zip, archive()).unwrap();
        req.artifact = Some(zip);
        let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();
        let Run::Execute(before) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(before.exit_code(), 6);
        assert_eq!(before.operation.baseline, Some(vec!["previous".into()]));
        assert!(before.receipt.is_none());
        listed.store(true, Ordering::SeqCst);
        let reopened = PublishEngine::new(&dd, &journal, &[]).unwrap();
        let after = reopened.status(&req.op_id).await.unwrap();
        assert_eq!(after.operation.state, State::Verified);
        assert_eq!(after.receipt.unwrap().remote_id, "new");
        assert_eq!(server.count("POST", "/addon/create"), 1);
        assert_eq!(server.count("GET", "/addon/addon_versions"), 1);
        assert_eq!(server.count("GET", "/download"), 0);
    }

    #[tokio::test]
    async fn dd_storage_upgrade_and_granted_headers() {
        let dd = Dd::new("fixture", TestSigner).unwrap();
        let grant = "http://a19-ui-res.s3v2.nie.netease.com/z%20p?Signature=a%2Fb";
        assert_eq!(
            dd.storage(&json!(grant)).unwrap().as_str(),
            grant.replacen("http:", "https:", 1)
        );
        assert!(
            dd.storage(&json!("http://a19-ui-media.s3v2.nie.netease.com/z"))
                .is_err()
        );
        let server = Server::start(|req, _| {
            assert_eq!(req.headers["content-type"], "custom/zip");
            assert_eq!(req.headers["x-amz-acl"], "private");
            assert!(!req.headers.contains_key("cookie"));
            Response::bytes(200, vec![]).delayed(std::time::Duration::ZERO)
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        dd.put(
            Url::parse(&format!(
                "{}/put?content-type=custom%2Fzip&X-Amz-Acl=private",
                server.url
            ))
            .unwrap(),
            vec![1],
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn share_swap_preflights_without_writes_and_detects_stale_selections_on_readback() {
        let detail = Arc::new(Mutex::new(
            json!({"sn":"share","game_type":10001,"backup_sn":"old","title":"T","desc":"D",
            "brief_desc":"B","display_imgs":["url"],"material":{"items":[{"name":"Old"}],"inner_version":{"Old":1}}}),
        ));
        let state = detail.clone();
        let server = Server::start(move |req, _| match req.path.split('?').next().unwrap() {
            "/game_type/list" => result(json!({"list":[{"game_type":10001}]})),
            "/share/detail" => result(state.lock().unwrap().clone()),
            "/share/list" => result(json!({"shares":[{"sn":"share","audit_state":"ready"}]})),
            "/backup/list" => result(json!({"list":[{"sn":"new"},{"sn":"wrong"}]})),
            "/backup/detail" if req.path.contains("wrong") => {
                result(json!({"sn":"wrong","game_type":7}))
            }
            "/backup/detail" if req.path.contains("missing") => result(Value::Null),
            "/backup/detail" => {
                assert!(req.path.contains("sn=new"));
                result(json!({"sn":"new","game_type":10001,
                    "material":{"items":[{"name":"Icons"},{"name":"Buttons"}]}}))
            }
            "/share/modify" => {
                let mut body: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(
                    body["material"],
                    json!({
                        "items":[{"name":"Icons"}], "inner_version":{"Buttons":1,"Icons":2}
                    })
                );
                assert!(body.get("material_names").is_none());
                assert!(body.get("material_update_names").is_none());
                body["sn"] = json!("share");
                body["game_type"] = json!(10001);
                // DD acknowledged the title and backup change but kept the old component.
                body["material"] = json!({"items":[{"name":"Old"}],"inner_version":{"Old":1}});
                *state.lock().unwrap() = body;
                result(json!({"sn":"share"}))
            }
            other => panic!("unexpected DD path {other}"),
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let tmp = tempdir().unwrap();
        let journal = tmp.path().join("journal");
        let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();
        for (action, id) in [(Action::Create, None), (Action::Update, Some("share"))] {
            for (sn, ok) in [("new", true), ("wrong", false), ("missing", false)] {
                let req = request(
                    Resource::Share,
                    action,
                    id,
                    json!({"backup_sn":sn,"title":"Changed","brief_desc":"B","desc":"D","display_imgs":["url"],"material_names":["Icons"]}),
                );
                let report = engine.preflight_online(&req).await.unwrap();
                assert_eq!(report.ok, ok);
                for name in ["dd_share_backup", "dd_share_form"] {
                    assert_eq!(
                        report.checks.iter().find(|c| c.name == name).unwrap().ok,
                        ok
                    );
                }
            }
        }
        assert!(!journal.exists());
        assert!(server.calls().iter().all(|r| r.method == "GET"));
        let req = request(
            Resource::Share,
            Action::Update,
            Some("share"),
            json!({"backup_sn":"new","title":"Changed","material_names":["Icons"],"material_update_names":["Icons"]}),
        );
        let planned: Value = serde_json::from_str(&dd.evidence(&req, None).unwrap()).unwrap();
        assert_eq!(planned["fields"], json!(["backup_sn", "title"]));
        assert_eq!(planned["selections"]["material_names"], json!(["Icons"]));
        let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!()
        };
        assert_ne!(out.operation.state, State::Verified);
        {
            let mut d = detail.lock().unwrap();
            d["material"] =
                json!({"items":[{"name":"Icons"}],"inner_version":{"Buttons":1,"Icons":2}});
            d["title"] = json!("Stale title");
        }
        assert_ne!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        detail.lock().unwrap()["title"] = json!("Changed");
        assert_eq!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        assert_eq!(server.count("POST", "/share/modify"), 1);
    }

    #[tokio::test]
    async fn dd_share_modify_readback_and_delete_after_review() {
        let reviewing = Arc::new(AtomicBool::new(true));
        let pending = reviewing.clone();
        let state = Mutex::new(
            json!({"sn":"share","game_type":10001,"backup_sn":"backup","title":"Before","brief_desc":"brief","desc":"desc","display_imgs":["https://test.invalid/image"],"need_buy":0,"wtf":{"accounts":[{"name":"A","servers":[]}]},"known_wa":{"items":[{"uid":"kept"}],"inner_version":{}}}),
        );
        let deleted = AtomicBool::new(false);
        let server=Server::start(move |req,_|match req.path.split('?').next().unwrap() {
            "/backup/detail"=>result(json!({"sn":"backup","game_type":10001})),
            "/share/detail"=>result(state.lock().unwrap().clone()),
            "/share/modify"=>{
                let mut body:Value=serde_json::from_slice(&req.body).unwrap();
                assert_eq!(body["share_sn"],"share"); assert!(body.get("sn").is_none());
                assert_eq!(body["need_buy"],1);
                for group in SHARE_GROUPS {assert!(body[group]["items"].is_array() && body[group]["inner_version"].is_object());}
                assert_eq!(body["known_wa"]["items"][0]["uid"],"kept");
                body["sn"]=json!("share"); body["game_type"]=json!(10001); *state.lock().unwrap()=body;
                Response::json(200,json!({"code":0}))
            }
            "/share/list"=>{
                let rows=if deleted.load(Ordering::SeqCst) {json!([])} else {json!([{"sn":"share","audit_state":if pending.load(Ordering::SeqCst) {"not_ready"} else {"ready"}}])};
                result(json!({"shares":rows}))
            }
            "/share/delete"=>{assert_eq!(serde_json::from_slice::<Value>(&req.body).unwrap(),json!({"sn":"share"}));deleted.store(true,Ordering::SeqCst);Response::json(200,json!({"code":0}))}
            _=>panic!("unexpected share call"),
        }).await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let tmp = tempdir().unwrap();
        let engine = PublishEngine::new(&dd, &tmp.path().join("journal"), &[]).unwrap();
        let req = request(
            Resource::Share,
            Action::Update,
            Some("share"),
            json!({"title":"After","need_buy":true}),
        );
        let Run::Execute(before) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(before.exit_code(), 6);
        reviewing.store(false, Ordering::SeqCst);
        assert_eq!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        assert_eq!(
            engine.delete(&req.op_id).await.unwrap().operation.state,
            State::Deleted
        );
        assert_eq!(server.count("POST", "/share/modify"), 1);
    }

    #[tokio::test]
    async fn dd_qr_round_trip_and_account_bound_renewal() {
        let polls = AtomicUsize::new(0);
        let server = Server::start(move |req, base| match req.path.split('?').next().unwrap() {
            "/qrcode/getqrcodeid" => {
                assert!(req.path.contains("product=cc_team"));
                Response::bytes(200, br#"qr({"l":{"i":"uuid123"}});"#.to_vec())
            }
            "/qrcode/qrcodeauth" => {
                assert!(req.path.contains("uuid=uuid123") && req.path.contains("newQrCode=1"));
                Response::json(
                    200,
                    match polls.fetch_add(1, Ordering::SeqCst) {
                        0 => json!({"retCode":"408"}),
                        1 => json!({"retCode":409}),
                        _ => json!({"retCode":200,"crossSetCookieUrl":format!("{base}/cross")}),
                    },
                )
            }
            "/cross" => Response::bytes(302, vec![]).header("Location", "/complete".into()),
            "/complete" => Response::bytes(200, vec![]).header(
                "Set-Cookie",
                "NTES_YD_SESS=fixture-cookie; Path=/; HttpOnly".into(),
            ),
            "/server/ts" => {
                assert!(!req.headers.contains_key("cookie"));
                result(json!({"ts":12000,"duration":300}))
            }
            "/login/dflogin" => {
                assert_eq!(req.headers["cookie"], "NTES_YD_SESS=fixture-cookie");
                assert_eq!(req.headers["x-w163-token"], "");
                assert_eq!(req.headers["x-timestamp"], "12000");
                result(json!({"uid":123,"token":"fixture-token"}))
            }
            _ => panic!("unexpected auth endpoint"),
        })
        .await;
        let auth = DdAuthClient::with_endpoints(&server.url, &server.url).unwrap();
        let qr = auth.start_qr().await.unwrap();
        assert!(qr.qr_url.starts_with(QR_ORIGIN) && qr.qr_url.ends_with("uuid=uuid123"));
        assert_eq!(
            auth.poll_qr(&qr).await.unwrap(),
            (QrPollState::Waiting, None)
        );
        assert_eq!(
            auth.poll_qr(&qr).await.unwrap(),
            (QrPollState::Scanned, None)
        );
        let (state, cookie) = auth.poll_qr(&qr).await.unwrap();
        assert_eq!(state, QrPollState::Confirmed);
        let session = auth
            .exchange_dflogin(&cookie.unwrap(), &TestSigner)
            .await
            .unwrap();
        assert!(
            matches!(&session,StoredSession::Dd{uid,token:Some(token),..} if uid=="123" && token=="fixture-token")
        );
        struct FixtureCipher;
        impl crate::session::SessionCipher for FixtureCipher {
            fn encrypt(&self, bytes: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
                Ok(bytes.to_vec())
            }
            fn decrypt(&self, bytes: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
                Ok(bytes.to_vec())
            }
        }
        let tmp = tempdir().unwrap();
        let store = Arc::new(crate::session::SessionStore::with_cipher(
            tmp.path(),
            FixtureCipher,
        ));
        let mut stored = session.clone();
        if let StoredSession::Dd { token, dd_root, .. } = &mut stored {
            *token = Some("expired".into());
            *dd_root = Some("selected-dd".into());
        }
        store.save("123", &stored).unwrap();
        let mut other = stored.clone();
        if let StoredSession::Dd { uid, .. } = &mut other {
            *uid = "456".into();
        }
        let client = || DdAuthClient::with_endpoints(&server.url, &server.url).unwrap();
        assert!(matches!(
            nep::DdSessionSigner::open(client(), TestSigner, other, Some(store.clone())).await,
            Err(PublishError::Capability(_))
        ));
        assert!(store.load(PlatformId::Dd, "456").unwrap().is_none());
        assert_eq!(
            store.load(PlatformId::Dd, "123").unwrap().as_ref(),
            Some(&stored)
        );
        let signer = nep::DdSessionSigner::open(client(), TestSigner, stored, Some(store.clone()))
            .await
            .unwrap();
        assert_eq!(
            store.load(PlatformId::Dd, "123").unwrap().as_ref(),
            Some(signer.session())
        );
        assert!(
            matches!(signer.session(),StoredSession::Dd{token:Some(t),dd_root:Some(p),..} if t=="fixture-token" && p==std::path::Path::new("selected-dd"))
        );

        assert_eq!(signer.account_id(), Some("123"));
        assert!(
            signer
                .sign(&Url::parse("https://unrelated.invalid/").unwrap(), None)
                .is_err()
        );
        assert!(matches!(
            Dd::with_endpoint("456", &server.url, signer),
            Err(PublishError::Capability(_))
        ));
    }

    #[tokio::test]
    async fn dd_metadata_only_plugin_edit_preserves_detail_and_deletes_by_sn() {
        let saved = Mutex::new(
            json!({"sn":"addon","game_types":[10001],"name":"Before","extension":{"value":7},"second_category_ids":[4,"999"],
                "author_sn":"readonly","status":1,"downloads":123,"is_owner":true,"vip_levels":null,
                "latest_version":{"sn":57,"file_path":"","version":"4.1","release_type":2,"game_versions":["12.1"]}}),
        );
        let deleted = AtomicBool::new(false);
        let server = Server::start(move |req, _| match req.path.split('?').next().unwrap() {
            "/addon/detail_v2" => result(saved.lock().unwrap().clone()),
            "/addon/addon_versions" => result(json!([
                {"sn":56, "version":"4.1", "file_path":"https://uires.w.163.com/old.zip"},
                {"sn":"57", "version":"4.1", "file_path":"https://uires.w.163.com/addon.zip"}
            ])),
            "/addon/modify" => {
                let v: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(v["extension"], json!({"value":7}));
                assert_eq!(v["detail_url"], "https://uires.w.163.com/addon.zip");
                assert_eq!(v["version"], "4.1");
                assert_eq!(v["release_type"], 3);
                assert_eq!(v["game_versions"], json!(["12.1"]));
                assert_eq!(v["sn"], "addon");
                assert_eq!(v["second_category_ids"], json!([4]));
                assert_eq!(v["vip_levels"], json!([]));
                for key in ["is_owner", "downloads", "author_sn", "status", "game_types"] {
                    assert!(v.get(key).is_none(), "{key}");
                }
                assert!(v.get("latest_version").is_none());
                let mut existing = saved.lock().unwrap();
                existing["name"] = v["name"].clone();
                existing["update_desc"] = json!("one\r\ntwo");
                existing["html_desc"] = json!("one\ntwo");
                existing["latest_version"]["release_type"] = v["release_type"].clone();
                Response::json(200, json!({"code":0}))
            }
            "/addon/addon_list" => result(if deleted.load(Ordering::SeqCst) {
                json!([])
            } else {
                json!([{"sn":"addon"}])
            }),
            "/addon/delete" => {
                assert_eq!(
                    serde_json::from_slice::<Value>(&req.body).unwrap(),
                    json!({"sn":"addon"})
                );
                deleted.store(true, Ordering::SeqCst);
                Response::json(200, json!({"code":0}))
            }
            _ => panic!("unexpected metadata-only request"),
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let tmp = tempdir().unwrap();
        let engine = PublishEngine::new(&dd, &tmp.path().join("journal"), &[]).unwrap();
        let req = request(
            Resource::Plugin,
            Action::Update,
            Some("addon"),
            json!({"name":"After","release_type":"alpha", "update_desc":"one\ntwo", "html_desc":"one\r\ntwo"}),
        );
        let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(outcome.operation.state, State::Verified);
        assert_eq!(server.count("GET", "/file/upload"), 0);
        let mut legacy = outcome.operation;
        let raw = json!({"update_desc":"one\r\ntwo"});
        legacy.evidence =
            Some(json!({"fields":["update_desc"],"hash":http::fingerprint(&raw)}).to_string());
        let receipt = outcome.receipt.unwrap();
        assert_eq!(
            dd.readback(&legacy, Some(&receipt)).await.unwrap(),
            Readback::Verified(receipt)
        );
        assert_eq!(
            engine.delete(&req.op_id).await.unwrap().operation.state,
            State::Deleted
        );
    }

    #[tokio::test]
    async fn dd_string_create_edit_and_delete_use_version_and_content_evidence() {
        let stored = Mutex::new(None::<Value>);
        let server=Server::start(move |req,_|match req.path.split('?').next().unwrap() {
            "/wa/list"=>result(json!({"wa_list":if stored.lock().unwrap().is_some() {json!([{"sn":"string"}])} else {json!([])}})),
            "/wa/detail"=>result(stored.lock().unwrap().clone().unwrap()),
            "/wa/create"|"/wa/modify"=>{
                let mut body:Value=serde_json::from_slice(&req.body).unwrap();
                if req.path=="/wa/create" {
                    assert_eq!(body["version"],"0");
                    assert_eq!(body["category_ids"],json!(["ui_original"]));
                    assert_eq!(body["file_install_path"],"Interface/Addons");
                    assert_eq!(body["parse_wa_id"],""); assert_eq!(body["parse_wa_uid"],"");
                    assert_eq!(body["content"],"EditMode:example");
                } else {
                    assert_eq!(body["version"],"10000000000000000000000000000");
                    assert_eq!(body["sn"],"string");
                    assert_eq!(body["parse_wa_id"],"FixtureWA"); assert_eq!(body["parse_wa_uid"],"wa-uid");
                    assert_eq!(body["content"],"!WA:2!Fixture");
                }
                body["sn"]=json!("string");
                *stored.lock().unwrap()=Some(body);
                Response::json(200,json!({"code":0}))
            }
            "/wa/delete"=>{assert_eq!(serde_json::from_slice::<Value>(&req.body).unwrap(),json!({"sn":"string"}));*stored.lock().unwrap()=None; Response::json(200,json!({"code":0}))}
            _=>panic!("unexpected DD string request"),
        }).await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let tmp = tempdir().unwrap();
        let engine = PublishEngine::new(&dd, &tmp.path().join("journal"), &[]).unwrap();
        let mut create = request(
            Resource::WeakAura,
            Action::Create,
            None,
            json!({"name":"Fixture","version":"0","parse_wa_id":"stale","parse_wa_uid":"stale"}),
        );
        let file = tmp.path().join("string.txt");
        std::fs::write(&file, "EditMode:example").unwrap();
        create.artifact = Some(file.clone());
        let Run::Execute(out) = engine.run(PlanMode::Execute, &create).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(out.operation.state, State::Verified);
        let mut update = request(
            Resource::WeakAura,
            Action::Update,
            Some("string"),
            json!({"version":"0"}),
        );
        update.op_id = "duplicate".into();
        assert!(matches!(
            engine.run(PlanMode::Execute, &update).await,
            Err(PublishError::Input(_))
        ));
        assert_eq!(server.count("POST", "/wa/modify"), 0);
        update.op_id = "next".into();
        update.metadata = json!({"version":"10000000000000000000000000000","parse_wa_id":"FixtureWA","parse_wa_uid":"wa-uid"});
        std::fs::write(&file, "!WA:2!Fixture").unwrap();
        update.artifact = Some(file);
        let Run::Execute(out) = engine.run(PlanMode::Execute, &update).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(out.operation.state, State::Verified);
        assert_eq!(
            engine.delete(&update.op_id).await.unwrap().operation.state,
            State::Deleted
        );
    }

    #[tokio::test]
    async fn dd_share_create_correlates_without_an_ack_id() {
        let saved = Mutex::new(None::<Value>);
        let server = Server::start(move |req, _| match req.path.split('?').next().unwrap() {
            "/share/list" => {
                let rows = if saved.lock().unwrap().is_some() {
                    json!([{"sn":"share"}])
                } else {
                    json!([])
                };
                result(json!({"shares":rows}))
            }
            "/backup/detail" => result(
                json!({"sn":"backup","game_type":10001,"material":{"items":[{"name":"Icons"}]}}),
            ),
            "/share/create" => {
                let mut body: Value = serde_json::from_slice(&req.body).unwrap();
                assert!(
                    body.get("game_type").is_none()
                        && body.get("sn").is_none()
                        && body.get("share_sn").is_none()
                );
                assert_eq!(body["backup_sn"], "backup");
                assert_eq!(body["need_buy"], 0);
                assert_eq!(body["wtf"]["accounts"], json!([]));
                assert_eq!(body["retail_ui_config"]["enable_dd_setup_wizard"], true);
                body["sn"] = json!("share");
                *saved.lock().unwrap() = Some(body);
                Response::json(200, json!({"code":0}))
            }
            "/share/detail" => result(saved.lock().unwrap().clone().unwrap()),
            _ => panic!("unexpected DD share request"),
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let tmp = tempdir().unwrap();
        let engine = PublishEngine::new(&dd, &tmp.path().join("journal"), &[]).unwrap();
        let req = request(
            Resource::Share,
            Action::Create,
            None,
            json!({"title":"Fixture","brief_desc":"brief","desc":"body","display_imgs":["https://test.invalid/preview"],"backup_sn":"backup","retail_ui_config":{"enable_dd_setup_wizard":true}}),
        );
        let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(out.operation.state, State::Verified);
        assert_eq!(out.receipt.unwrap().remote_id, "share");
        assert_eq!(server.count("POST", "/share/create"), 1);
    }

    #[tokio::test]
    async fn dd_backup_upload_skips_reused_groups_and_accepts_empty_acks() {
        for (name, reject) in [
            ("Backup".to_string(), false),
            (String::new(), false),
            ("荔".repeat(14), true),
            ("荔".repeat(15), true),
        ] {
            use std::io::Write;
            let component = archive();
            let group = json!({"items":["Fixture"],"size":component.len(),"md5":hex::encode(Md5::digest(&component))});
            let manifest = json!({"name":name, "game_type":10001, "known_addon":group,"unknown_addon":group,"material":group,
            "wtf":{"accounts":[],"size":0,"md5":""},"font":{"items":[],"size":0,"md5":""}});
            let tmp = tempdir().unwrap();
            let file = tmp.path().join("backup.zip");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("manifest.json", options).unwrap();
            zip.write_all(manifest.to_string().as_bytes()).unwrap();
            for key in ["known_addon", "unknown_addon", "material"] {
                zip.start_file(format!("{key}.zip"), options).unwrap();
                zip.write_all(&component).unwrap();
            }
            zip.finish().unwrap();
            let deleted = AtomicBool::new(false);
            let content_matches = Arc::new(AtomicBool::new(!reject));
            let remote_matches = content_matches.clone();
            let server =
                Server::start(move |req, base| match req.path.split('?').next().unwrap() {
                    "/backup/pre_create" => {
                        let body: Value = serde_json::from_slice(&req.body).unwrap();
                        assert!(
                            body.get("name").is_none(),
                            "/backup/pre_create rejects a top-level name field"
                        );
                        result(json!({"sn":"backup","known_addon":{
                            "u_url":format!("{base}/backup-file")},"material":{"u_url":""}}))
                    }
                    "/backup-file" => {
                        assert_eq!(req.headers["content-type"], ZIP_MIME);
                        assert_eq!(req.headers["x-amz-acl"], "public-read");
                        assert_eq!(req.body, component);
                        assert!(
                            !req.headers.contains_key("cookie")
                                && !req.headers.contains_key("x-w163-token")
                        );
                        Response::bytes(200, vec![])
                    }
                    "/backup/finish_create" => Response::json(200, json!({"code":0})),
                    "/backup/modify_name" => {
                        Response::json(200, json!({"code":if reject { 4 } else { 0 }}))
                    }
                    "/game_type/list" => result(json!([{"game_type":10001}])),
                    "/share/list" => result(json!([])),
                    "/backup/delete" => {
                        deleted.store(true, Ordering::SeqCst);
                        result(Value::Null)
                    }
                    "/backup/detail" => {
                        let mut detail = manifest.clone();
                        detail["sn"] = json!("backup");
                        if reject || detail["name"] == "" {
                            detail["name"] = json!("server label");
                        }
                        if !remote_matches.load(Ordering::SeqCst) {
                            detail["material"]["items"] = json!(["other"]);
                        }
                        result(detail)
                    }
                    "/backup/list"
                        if deleted.load(Ordering::SeqCst) && !remote_matches.load(Ordering::SeqCst) =>
                    {
                        result(json!([]))
                    }
                    "/backup/list" => result(json!([{"sn":"backup"}])),
                    route => panic!("unexpected backup call {route}"),
                })
                .await;
            let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
            let engine = PublishEngine::new(&dd, &tmp.path().join("journal"), &[]).unwrap();
            let mut req = request(Resource::Backup, Action::Upload, None, json!({}));
            req.artifact = Some(file);
            if name.chars().count() > 14 {
                assert!(
                    matches!(engine.run(PlanMode::Execute, &req).await, Err(PublishError::Input(msg)) if msg.contains("14"))
                );
                assert!(server.calls().is_empty());
                continue;
            }
            let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execute")
            };
            assert_eq!(out.receipt.unwrap().remote_id, "backup");
            assert_eq!(
                server.count("POST", "/backup/modify_name"),
                usize::from(!name.is_empty())
            );
            assert_eq!(out.operation.backup_rename_unconfirmed.is_some(), reject);
            if reject {
                assert_eq!(out.operation.state, State::Unknown);
                assert!(matches!(
                    engine.delete(&req.op_id).await,
                    Err(PublishError::Pending(_))
                ));
                assert_eq!(server.count("POST", "/backup/delete"), 0);
                content_matches.store(true, Ordering::SeqCst);
                assert_eq!(
                    engine.status(&req.op_id).await.unwrap().operation.state,
                    State::Unknown
                );
                assert_eq!(
                    engine.delete(&req.op_id).await.unwrap().operation.state,
                    State::Unknown
                );
                content_matches.store(false, Ordering::SeqCst);
                assert_eq!(
                    engine.resume(&req.op_id).await.unwrap().operation.state,
                    State::Deleted
                );
                assert_eq!(server.count("POST", "/backup/delete"), 1);
            } else {
                assert_eq!(out.operation.state, State::Verified);
            }
            assert_eq!(server.count("PUT", "/backup-file"), 1);
            assert_eq!(server.count("POST", "/backup/finish_create"), 1);
        }
    }

    #[test]
    fn dd_qr_cookie_upgrade_scope() {
        let auth = DdAuthClient::new().unwrap();
        let mut url = Url::parse("http://reg.163.com/login?ticket=fixture").unwrap();
        auth.check_cookie_url(&mut url).unwrap();
        assert_eq!(url.scheme(), "https");
        for s in [
            "http://reg.163.com.evil.invalid/login",
            "https://user@reg.163.com/",
            "ftp://reg.163.com/",
            "http://127.0.0.1/",
        ] {
            assert!(auth.check_cookie_url(&mut Url::parse(s).unwrap()).is_err());
        }
    }

    #[test]
    fn live_dd_shapes_normalize_null_groups_and_uiapi_storage_host() {
        let http = Http::new("https://uiapi.w.163.com", "uiapi.w.163.com").unwrap();
        http.storage_url(
            "https://uiapi.w.163.com/file-api/client_s3_upload/test.zip",
            STORAGE_HOSTS,
        )
        .unwrap();

        let backup = json!({
            "name": "live",
            "known_addon": null,
            "unknown_addon": {"items": ["a"]},
            "material": {"items": null},
            "font": null,
            "wtf": {"accounts": null}
        });
        let projected = backup_projection(&backup).unwrap();
        assert_eq!(projected["groups"]["known_addon"], json!([]));
        assert_eq!(projected["groups"]["unknown_addon"], json!(["a"]));
        assert_eq!(projected["groups"]["wtf"], json!([]));

        assert_eq!(
            normalize_share_group(&Value::Null).unwrap(),
            json!({"items": [], "inner_version": {}})
        );
        assert_eq!(
            normalize_share_group(&json!({
                "items": ["Demo"],
                "inner_version": {},
                "size": 42,
                "url": "https://uires.w.163.com/x.zip"
            }))
            .unwrap(),
            json!({"items": ["Demo"], "inner_version": {}})
        );
        assert_eq!(
            normalize_share_wtf(&Value::Null).unwrap(),
            json!({"accounts": []})
        );
    }

    #[tokio::test]
    async fn live_dd_private_plugin_uses_addon_versions_and_init_wa_verifies() {
        let bytes = crate::fixture::archive();
        let archive_bytes = bytes.clone();
        let server = Server::start(move |req, base| match req.path.split('?').next().unwrap() {
            "/addon/detail_v2" => result(json!({
                "sn": "p1",
                "name": "Demo",
                "game_type": 10001,
                "addon_type": 0,
                "status": 1,
                "latest_version": {"version": "0.0.1", "file_path": ""}
            })),
            "/addon/addon_versions" => result(json!([
                {"version": "0.0.1", "file_path": format!("{base}/files/addon.zip")}
            ])),
            "/files/addon.zip" => Response::bytes(200, archive_bytes.clone()),
            "/wa/detail" => result(json!({
                "sn": "w1",
                "name": "LiveWA",
                "version": "1",
                "game_type": 10001,
                "is_public": false,
                "content": "",
                "state": "not_ready",
                "audit_state": "init"
            })),
            "/wa/list" => result(json!([{"sn": "w1", "name": "LiveWA"}])),
            route => panic!("unexpected route {route}"),
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("demo.zip");
        std::fs::write(&zip, &bytes).unwrap();
        let mut plugin_req = request(
            Resource::Plugin,
            Action::Create,
            None,
            json!({"name": "Demo", "version": "0.0.1", "game_type": 10001, "addon_type": 0, "status": 1}),
        );
        plugin_req.artifact = Some(zip);
        let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();
        let Run::Plan(plugin_plan) = engine.run(PlanMode::Plan, &plugin_req).await.unwrap() else {
            panic!("expected plan")
        };
        let mut op = plugin_plan.operation;
        op.finalizing = true;
        let receipt = Receipt {
            remote_id: "p1".into(),
        };
        assert_eq!(
            dd.readback(&op, Some(&receipt)).await.unwrap(),
            Readback::Verified(receipt)
        );

        let wa_file = dir.path().join("wa.txt");
        std::fs::write(&wa_file, "!WA:2!demo").unwrap();
        let mut wa_req = request(
            Resource::WeakAura,
            Action::Create,
            None,
            json!({"name": "LiveWA", "version": "1", "game_type": 10001, "is_public": false}),
        );
        wa_req.artifact = Some(wa_file);
        let Run::Plan(wa_plan) = engine.run(PlanMode::Plan, &wa_req).await.unwrap() else {
            panic!("expected plan")
        };
        let mut wa_op = wa_plan.operation;
        wa_op.finalizing = true;
        let wa_receipt = Receipt {
            remote_id: "w1".into(),
        };
        assert_eq!(
            dd.readback(&wa_op, Some(&wa_receipt)).await.unwrap(),
            Readback::Verified(wa_receipt)
        );
    }

    #[tokio::test]
    async fn dd_plugin_create_defaults_second_category_ids_and_omitted_vip_levels_verifies() {
        let bytes = crate::fixture::archive();
        let archive_bytes = bytes.clone();
        let seen_second_cats = Arc::new(Mutex::new(Vec::<Value>::new()));
        let cats_ref = seen_second_cats.clone();
        let server = Server::start(move |req, base| match req.path.split('?').next().unwrap() {
            "/file/upload" => result(json!({
                "url": format!("{base}/upload.zip"),
                "d_url": format!("{base}/files/addon.zip")
            })),
            "/upload.zip" => Response::bytes(200, vec![]),
            "/files/addon.zip" => Response::bytes(200, archive_bytes.clone()),
            "/addon/addon_list" => result(json!([])),
            "/addon/create" => {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                cats_ref
                    .lock()
                    .unwrap()
                    .push(body["second_category_ids"].clone());
                result(json!({"sn": "p-cat"}))
            }
            "/addon/detail_v2" => result(json!({
                "sn": "p-cat",
                "name": "Demo",
                "game_type": 10001,
                "is_owner": true,
                "second_category_ids": [999],
                "detail_imgs": ["https://uires.w.163.com/img1.png"],
                "latest_version": {
                    "version": "0.0.1",
                    "release_type": 1,
                    "file_path": format!("{base}/files/addon.zip")
                }
            })),
            route => panic!("unexpected route {route}"),
        })
        .await;
        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("demo.zip");
        std::fs::write(&zip, &bytes).unwrap();
        let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

        let mut create_req = request(
            Resource::Plugin,
            Action::Create,
            None,
            json!({"name": "Demo", "version": "0.0.1", "release_type": "release"}),
        );
        create_req.artifact = Some(zip);
        let Run::Execute(out) = engine.run(PlanMode::Execute, &create_req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(out.operation.state, State::Verified);
        assert_eq!(*seen_second_cats.lock().unwrap(), vec![json!([])]);

        let mut edit_req = request(
            Resource::Plugin,
            Action::Update,
            Some("p-cat"),
            json!({"vip_levels": [], "second_category_ids": null, "detail_imgs": ["https://uires.w.163.com/img1.png"]}),
        );
        edit_req.op_id = "edit-vip".into();
        let Run::Plan(edit_plan) = engine.run(PlanMode::Plan, &edit_req).await.unwrap() else {
            panic!("expected plan")
        };
        let receipt = Receipt {
            remote_id: "p-cat".into(),
        };
        assert_eq!(
            dd.readback(&edit_plan.operation, Some(&receipt))
                .await
                .unwrap(),
            Readback::Verified(receipt)
        );
    }

    #[tokio::test]
    async fn dd_qr_supports_ntes_sess_and_skips_deleted_yd_cookie() {
        let server = Server::start(move |req, base| match req.path.split('?').next().unwrap() {
            "/qrcode/getqrcodeid" => {
                Response::bytes(200, br#"qr({"l":{"i":"uuid-ntes"}});"#.to_vec())
            }
            "/qrcode/qrcodeauth" => Response::json(
                200,
                json!({"retCode": 200, "crossSetCookieUrl": format!("{base}/cross")}),
            ),
            "/cross" => Response::bytes(200, vec![])
                .header(
                    "Set-Cookie",
                    "NTES_YD_SESS=deleted; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/".into(),
                )
                .header(
                    "Set-Cookie",
                    "NTES_SESS=\"fixture-ntes-cookie\"; Path=/; HttpOnly".into(),
                )
                .header("Set-Cookie", "NTES_YD_SESS=stale; Max-Age=0; Path=/".into()),
            "/server/ts" => result(json!({"ts": 12000, "duration": 300})),
            "/login/dflogin" => {
                assert_eq!(req.headers["cookie"], "NTES_SESS=fixture-ntes-cookie");
                result(json!({"uid": 456, "token": "ntes-token"}))
            }
            route => panic!("unexpected route {route}"),
        })
        .await;
        let auth = DdAuthClient::with_endpoints(&server.url, &server.url).unwrap();
        let qr = auth.start_qr().await.unwrap();
        let (state, cookie) = auth.poll_qr(&qr).await.unwrap();
        assert_eq!(state, QrPollState::Confirmed);
        let cookie = cookie.expect("NTES_SESS cookie should be extracted");
        assert_eq!(cookie.name, DdSessionCookieName::NtesSess);
        assert_eq!(cookie.value, "fixture-ntes-cookie");
        let session = auth.exchange_dflogin(&cookie, &TestSigner).await.unwrap();
        assert!(matches!(
            &session,
            StoredSession::Dd {
                uid,
                cookie_name: DdSessionCookieName::NtesSess,
                token: Some(token),
                ..
            } if uid == "456" && token == "ntes-token"
        ));

        struct FixtureCipher;
        impl crate::session::SessionCipher for FixtureCipher {
            fn encrypt(&self, bytes: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
                Ok(bytes.to_vec())
            }
            fn decrypt(&self, bytes: &[u8], _: &[u8]) -> Result<Vec<u8>, PublishError> {
                Ok(bytes.to_vec())
            }
        }
        let tmp = tempdir().unwrap();
        let store = Arc::new(crate::session::SessionStore::with_cipher(
            tmp.path(),
            FixtureCipher,
        ));
        store.save("456", &session).unwrap();
        let signer = nep::DdSessionSigner::open(
            DdAuthClient::with_endpoints(&server.url, &server.url).unwrap(),
            TestSigner,
            session,
            Some(store.clone()),
        )
        .await
        .unwrap();
        let signed = signer
            .sign(
                &Url::parse(&format!("{}/addon/list", server.url)).unwrap(),
                None,
            )
            .unwrap();
        assert!(
            signed
                .headers
                .iter()
                .any(|(k, v)| k == "cookie" && v == "NTES_SESS=fixture-ntes-cookie"),
            "signed request headers must preserve NTES_SESS: {:?}",
            signed.headers
        );
        assert!(matches!(
            store.load(PlatformId::Dd, "456").unwrap(),
            Some(StoredSession::Dd {
                cookie_name: DdSessionCookieName::NtesSess,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn dd_qr_falls_back_to_auth_cookie_and_reports_observed_names_without_values() {
        let auth_only_server =
            Server::start(move |req, base| match req.path.split('?').next().unwrap() {
                "/qrcode/getqrcodeid" => {
                    Response::bytes(200, br#"qr({"l":{"i":"uuid-auth"}});"#.to_vec())
                }
                "/qrcode/qrcodeauth" => Response::json(
                    200,
                    json!({"retCode": 200, "crossSetCookieUrl": format!("{base}/cross")}),
                )
                .header(
                    "Set-Cookie",
                    "NTES_SESS=auth-header-cookie; Path=/; HttpOnly".into(),
                ),
                "/cross" => Response::bytes(200, vec![]),
                route => panic!("unexpected route {route}"),
            })
            .await;
        let auth =
            DdAuthClient::with_endpoints(&auth_only_server.url, &auth_only_server.url).unwrap();
        let qr = auth.start_qr().await.unwrap();
        let (state, cookie) = auth.poll_qr(&qr).await.unwrap();
        assert_eq!(state, QrPollState::Confirmed);
        let cookie = cookie.unwrap();
        assert_eq!(cookie.name, DdSessionCookieName::NtesSess);
        assert_eq!(cookie.value, "auth-header-cookie");

        let missing_server =
            Server::start(move |req, base| match req.path.split('?').next().unwrap() {
                "/qrcode/getqrcodeid" => {
                    Response::bytes(200, br#"qr({"l":{"i":"uuid-miss"}});"#.to_vec())
                }
                "/qrcode/qrcodeauth" => Response::json(
                    200,
                    json!({"retCode": 200, "crossSetCookieUrl": format!("{base}/cross")}),
                ),
                "/cross" => Response::bytes(200, vec![])
                    .header("Set-Cookie", "P_INFO=secret-pinfo-val; Path=/".into())
                    .header("Set-Cookie", "S_INFO=secret-sinfo-val; Path=/".into()),
                route => panic!("unexpected route {route}"),
            })
            .await;
        let auth = DdAuthClient::with_endpoints(&missing_server.url, &missing_server.url).unwrap();
        let qr = auth.start_qr().await.unwrap();
        let err = auth.poll_qr(&qr).await.unwrap_err().to_string();
        assert!(
            err.contains("DD QR confirmation omitted its session cookie")
                && err.contains("P_INFO, S_INFO"),
            "{err}"
        );
        assert!(!err.contains("secret-pinfo-val") && !err.contains("secret-sinfo-val"));
    }

    #[test]
    fn dd_session_cookie_config_parsing_and_ntes_sess_redaction() {
        let explicit_ntes = DdSessionCookie::parse_config_value("NTES_SESS=abc==").unwrap();
        assert_eq!(explicit_ntes.name, DdSessionCookieName::NtesSess);
        assert_eq!(explicit_ntes.value, "abc==");
        assert!(!format!("{explicit_ntes:?}").contains("abc=="));

        let explicit_yd = DdSessionCookie::parse_config_value("NTES_YD_SESS=yd-val").unwrap();
        assert_eq!(explicit_yd.name, DdSessionCookieName::NtesYdSess);
        assert_eq!(explicit_yd.value, "yd-val");

        let bare = DdSessionCookie::parse_config_value("bare-base64==").unwrap();
        assert_eq!(bare.name, DdSessionCookieName::NtesYdSess);
        assert_eq!(bare.value, "bare-base64==");

        assert!(DdSessionCookie::parse_config_value("NTES_SESS=").is_err());
        assert!(safe_message(&json!({"msg": "bad NTES_SESS header"})).is_none());
        assert!(http::echoes_credential(
            &json!({"ntes_sess": "top-secret-sess"}),
            "echo top-secret-sess"
        ));
    }

    #[tokio::test]
    async fn dd_plugin_uploads_local_logo_and_detail_images_and_catalog_works() {
        let bytes = crate::fixture::archive();
        let archive_bytes = bytes.clone();
        let dir = tempdir().unwrap();
        let zip = dir.path().join("addon.zip");
        let logo = dir.path().join("logo.png");
        let shot = dir.path().join("shot.jpg");
        std::fs::write(&zip, &bytes).unwrap();
        std::fs::write(&logo, b"\x89PNG\r\n\x1a\nlogo").unwrap();
        std::fs::write(&shot, b"\xff\xd8\xff\xe0shot").unwrap();

        let created = Arc::new(Mutex::new(None::<Value>));
        let created_ref = Arc::clone(&created);
        let media_puts = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let puts_ref = Arc::clone(&media_puts);
        let grant_seq = AtomicUsize::new(0);
        let server = Server::start(move |req, base| match req.path.split('?').next().unwrap() {
            "/file/upload" => {
                if req.path.contains("file_type=a19-ui-media") {
                    assert!(req.path.contains("business_id=img"));
                    let n = grant_seq.fetch_add(1, Ordering::SeqCst);
                    result(json!({
                        "url": format!("{base}/put-media/{n}"),
                        "d_url": format!("{base}/media/{n}.img")
                    }))
                } else {
                    result(json!({
                        "url": format!("{base}/put-addon"),
                        "d_url": format!("{base}/files/addon.zip")
                    }))
                }
            }
            "/put-addon" => Response::bytes(200, vec![]),
            p if p.starts_with("/put-media/") => {
                puts_ref.lock().unwrap().push((
                    req.headers.get("content-type").cloned().unwrap_or_default(),
                    req.body.clone(),
                ));
                Response::bytes(200, vec![])
            }
            "/files/addon.zip" => Response::bytes(200, archive_bytes.clone()),
            "/addon/addon_list" => result(json!([])),
            "/addon/create" => {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                *created_ref.lock().unwrap() = Some(body);
                result(json!({"sn": "p-media"}))
            }
            "/addon/detail_v2" => result(json!({
                "sn": "p-media",
                "name": "MediaAddon",
                "game_type": 7,
                "is_owner": true,
                "logo": format!("{base}/media/0.img"),
                "detail_imgs": [format!("{base}/media/1.img")],
                "latest_version": {
                    "version": "1.0.0",
                    "release_type": 1,
                    "file_path": format!("{base}/files/addon.zip")
                }
            })),
            "/game_type/list" => result(json!([{"game_type": 7, "name": "无限服"}])),
            "/game_versions/list" => result(json!(["1.60.1"])),
            "/addon/category" => result(json!([{"id": 1014, "name": "副本"}])),
            route => panic!("unexpected DD route: {route}"),
        })
        .await;

        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

        // Reject ambiguous logo + logo_file locally.
        let mut bad = request(
            Resource::Plugin,
            Action::Create,
            None,
            json!({
                "name": "Bad",
                "version": "1.0.0",
                "logo": "https://example.org/a.png",
                "logo_file": logo.to_str().unwrap()
            }),
        );
        bad.artifact = Some(zip.clone());
        assert!(matches!(
            engine.run(PlanMode::Plan, &bad).await,
            Err(PublishError::Input(_))
        ));

        let mut req = request(
            Resource::Plugin,
            Action::Create,
            None,
            json!({
                "name": "MediaAddon",
                "version": "1.0.0",
                "logo_file": logo.to_str().unwrap(),
                "detail_img_files": [shot.to_str().unwrap()]
            }),
        );
        req.target.project = "7".into();
        req.artifact = Some(zip);
        let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Verified);
        let body = created.lock().unwrap().clone().unwrap();
        assert!(body.get("logo_file").is_none());
        assert!(body.get("detail_img_files").is_none());
        assert_eq!(body["logo"], format!("{}/media/0.img", server.url));
        assert_eq!(
            body["detail_imgs"],
            json!([format!("{}/media/1.img", server.url)])
        );
        {
            let puts = media_puts.lock().unwrap();
            assert_eq!(puts.len(), 2);
            assert_eq!(puts[0].0, "image/png");
            assert_eq!(puts[1].0, "image/jpeg");
        }

        let catalog = dd.catalog(Some(Resource::Plugin), Some("7")).await.unwrap();
        assert_eq!(catalog.platform, PlatformId::Dd);
        assert_eq!(catalog.game_versions["game_versions"], json!(["1.60.1"]));
        assert_eq!(catalog.categories[0]["id"], 1014);
    }

    #[tokio::test]
    async fn dd_mixed_media_evidence_covers_share_plugin_and_wa_readback() {
        let dir = tempdir().unwrap();
        let img = dir.path().join("preview.png");
        let logo = dir.path().join("logo.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\npreview").unwrap();
        std::fs::write(&logo, b"\x89PNG\r\n\x1a\nlogo").unwrap();

        let state = Arc::new(Mutex::new(json!({
            "stale_media": false,
            "share_detail": {
                "sn": "sh-1",
                "game_type": 7,
                "is_owner": true,
                "audit_state": "pass",
                "backup_sn": "b1",
                "title": "Start",
                "brief_desc": "Brief",
                "desc": "Desc",
                "display_imgs": ["https://uires.w.163.com/img/img/keep"],
                "need_buy": 0,
                "material": {"items": [{"name": "Icons", "desc": ""}], "inner_version": {"Icons": 1}},
                "wtf": {"accounts": [{"name": "A", "servers": [{"name": "S", "items": ["Role"]}]}]}
            },
            "plugin_detail": {
                "sn": "pl-1",
                "name": "PluginOne",
                "game_type": 7,
                "is_owner": true,
                "logo": "https://uires.w.163.com/img/img/old-logo",
                "detail_imgs": ["https://uires.w.163.com/img/img/old-detail"],
                "latest_version": {
                    "sn": "ver-1",
                    "version": "1.0.0",
                    "release_type": 1,
                    "file_path": "https://uires.w.163.com/files/addon.zip"
                }
            },
            "wa_detail": {
                "sn": "wa-1",
                "name": "WaOne",
                "game_type": 7,
                "is_owner": true,
                "version": "1",
                "content": "!WA:2!DemoBody",
                "display_imgs": ["https://uires.w.163.com/img/img/old-wa"]
            }
        })));
        let state_ref = Arc::clone(&state);
        let grant_seq = AtomicUsize::new(0);
        let server = Server::start(move |req, base| {
            let route = req.path.split('?').next().unwrap();
            match route {
                "/file/upload" => {
                    let n = grant_seq.fetch_add(1, Ordering::SeqCst);
                    result(json!({
                        "url": format!("{base}/put-media/{n}"),
                        "d_url": format!("{base}/media/{n}.png")
                    }))
                }
                p if p.starts_with("/put-media/") => Response::bytes(200, vec![]),
                "/backup/detail" => {
                    let sn = if req.path.contains("sn=b2") { "b2" } else { "b1" };
                    let mat = if sn == "b2" { "Buttons" } else { "Icons" };
                    result(json!({
                        "sn": sn,
                        "game_type": 7,
                        "is_owner": true,
                        "material": {"items": [{"name": mat, "desc": ""}]},
                        "wtf": {"accounts": [{"name": "A", "servers": [{"name": "S", "items": ["Role"]}]}]}
                    }))
                }
                "/share/list" => {
                    let s = state_ref.lock().unwrap();
                    let sn = s["share_detail"]["sn"].clone();
                    result(json!([{"sn": sn, "audit_state": "pass"}]))
                }
                "/share/create" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    let mut s = state_ref.lock().unwrap();
                    let mut detail = body;
                    detail["sn"] = json!("sh-new");
                    detail["game_type"] = json!(7);
                    detail["is_owner"] = json!(true);
                    detail["audit_state"] = json!("pass");
                    if s["stale_media"] == true {
                        detail["display_imgs"] = json!(["https://uires.w.163.com/img/img/keep"]);
                    }
                    s["share_detail"] = detail;
                    result(json!({"sn": "sh-new"}))
                }
                "/share/modify" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    let mut s = state_ref.lock().unwrap();
                    let mut detail = body;
                    detail["sn"] = detail["share_sn"].clone();
                    detail["game_type"] = json!(7);
                    detail["is_owner"] = json!(true);
                    detail["audit_state"] = json!("pass");
                    if s["stale_media"] == true {
                        detail["display_imgs"] = json!(["https://uires.w.163.com/img/img/keep"]);
                    }
                    s["share_detail"] = detail;
                    result(json!({"sn": s["share_detail"]["sn"]}))
                }
                "/share/detail" => result(state_ref.lock().unwrap()["share_detail"].clone()),
                "/addon/detail_v2" => result(state_ref.lock().unwrap()["plugin_detail"].clone()),
                "/addon/modify" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    let mut s = state_ref.lock().unwrap();
                    if s["stale_media"] == true {
                        s["plugin_detail"]["detail_imgs"] =
                            json!(["https://uires.w.163.com/img/img/keep-plugin"]);
                    } else {
                        s["plugin_detail"]["detail_imgs"] = body["detail_imgs"].clone();
                        s["plugin_detail"]["logo"] = body["logo"].clone();
                    }
                    result(json!({"sn": "pl-1"}))
                }
                "/wa/detail" => result(state_ref.lock().unwrap()["wa_detail"].clone()),
                "/wa/modify" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    let mut s = state_ref.lock().unwrap();
                    s["wa_detail"]["version"] = body["version"].clone();
                    if s["stale_media"] == true {
                        s["wa_detail"]["display_imgs"] =
                            json!(["https://uires.w.163.com/img/img/keep-wa"]);
                    } else {
                        s["wa_detail"]["display_imgs"] = body["display_imgs"].clone();
                    }
                    result(json!({"sn": "wa-1"}))
                }
                route => panic!("unexpected DD route: {route}"),
            }
        })
        .await;

        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

        // 1. Share create with mixed display_imgs + display_img_files verifies on combined URLs.
        let mut create_share = request(
            Resource::Share,
            Action::Create,
            None,
            json!({
                "backup_sn": "b1",
                "title": "MixedCreate",
                "brief_desc": "Brief",
                "desc": "Desc",
                "display_imgs": ["https://uires.w.163.com/img/img/keep"],
                "display_img_files": [img.to_str().unwrap()]
            }),
        );
        create_share.op_id = "op-share-create-mixed".into();
        create_share.target.project = "7".into();
        let Run::Execute(out) = engine.run(PlanMode::Execute, &create_share).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Verified);
        assert_eq!(
            state.lock().unwrap()["share_detail"]["display_imgs"],
            json!([
                "https://uires.w.163.com/img/img/keep",
                format!("{}/media/0.png", server.url)
            ])
        );

        // 2. Share PreserveCurrent update with mixed display_imgs + display_img_files verifies.
        let mut preserve_share = request(
            Resource::Share,
            Action::Update,
            Some("sh-new"),
            json!({
                "display_imgs": ["https://uires.w.163.com/img/img/keep"],
                "display_img_files": [img.to_str().unwrap()]
            }),
        );
        preserve_share.op_id = "op-share-preserve-mixed".into();
        preserve_share.target.project = "7".into();
        let Run::Execute(out) = engine
            .run(PlanMode::Execute, &preserve_share)
            .await
            .unwrap()
        else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Verified);

        // 3. Share backup swap + mixed display_img_files catches stale URL-only readback.
        state.lock().unwrap()["stale_media"] = json!(true);
        let mut stale_swap = request(
            Resource::Share,
            Action::Update,
            Some("sh-new"),
            json!({
                "backup_sn": "b2",
                "display_imgs": ["https://uires.w.163.com/img/img/keep"],
                "display_img_files": [img.to_str().unwrap()]
            }),
        );
        stale_swap.op_id = "op-share-swap-stale-media".into();
        stale_swap.target.project = "7".into();
        let Run::Execute(out) = engine.run(PlanMode::Execute, &stale_swap).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Unknown);
        // Once remote readback converges to merged URLs, status settles Verified.
        state.lock().unwrap()["stale_media"] = json!(false);
        state.lock().unwrap()["share_detail"]["display_imgs"] = json!([
            "https://uires.w.163.com/img/img/keep",
            format!("{}/media/2.png", server.url)
        ]);
        let settled = engine.status(&stale_swap.op_id).await.unwrap();
        assert_eq!(settled.operation.state, State::Verified);

        // 4. Plugin metadata-only update with mixed detail_imgs + detail_img_files and logo: null + logo_file.
        let mut plugin_upd = request(
            Resource::Plugin,
            Action::Update,
            Some("pl-1"),
            json!({
                "logo": null,
                "logo_file": logo.to_str().unwrap(),
                "detail_imgs": ["https://uires.w.163.com/img/img/keep-plugin"],
                "detail_img_files": [img.to_str().unwrap()]
            }),
        );
        plugin_upd.op_id = "op-plugin-mixed-media".into();
        plugin_upd.target.project = "7".into();
        let Run::Execute(out) = engine.run(PlanMode::Execute, &plugin_upd).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Verified);

        // 5. WeakAura update with mixed display_imgs + display_img_files verifies and rejects stale readback.
        state.lock().unwrap()["stale_media"] = json!(true);
        let mut wa_upd = request(
            Resource::WeakAura,
            Action::Update,
            Some("wa-1"),
            json!({
                "version": "2",
                "display_imgs": ["https://uires.w.163.com/img/img/keep-wa"],
                "display_img_files": [img.to_str().unwrap()]
            }),
        );
        wa_upd.op_id = "op-wa-mixed-media".into();
        wa_upd.target.project = "7".into();
        let Run::Execute(out) = engine.run(PlanMode::Execute, &wa_upd).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Unknown);
        state.lock().unwrap()["stale_media"] = json!(false);
        state.lock().unwrap()["wa_detail"]["display_imgs"] = json!([
            "https://uires.w.163.com/img/img/keep-wa",
            format!("{}/media/5.png", server.url)
        ]);
        let settled_wa = engine.status(&wa_upd.op_id).await.unwrap();
        assert_eq!(settled_wa.operation.state, State::Verified);

        // 6. Standalone display_img_files (no display_imgs in patch) also records and checks uploaded URLs.
        state.lock().unwrap()["stale_media"] = json!(true);
        let mut files_only_share = request(
            Resource::Share,
            Action::Update,
            Some("sh-new"),
            json!({
                "display_img_files": [img.to_str().unwrap()]
            }),
        );
        files_only_share.op_id = "op-share-files-only".into();
        files_only_share.target.project = "7".into();
        let Run::Execute(out) = engine
            .run(PlanMode::Execute, &files_only_share)
            .await
            .unwrap()
        else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Unknown);
        state.lock().unwrap()["stale_media"] = json!(false);
        state.lock().unwrap()["share_detail"]["display_imgs"] = json!([
            "https://uires.w.163.com/img/img/keep",
            format!("{}/media/2.png", server.url),
            format!("{}/media/6.png", server.url)
        ]);
        let settled_files_only = engine.status(&files_only_share.op_id).await.unwrap();
        assert_eq!(settled_files_only.operation.state, State::Verified);
    }

    #[tokio::test]
    async fn dd_legacy_dd_share_journal_claim_survives_status_and_resume() {
        let dir = tempdir().unwrap();
        let state = Arc::new(Mutex::new(json!({
            "stale": true,
            "detail": {
                "sn": "sh-legacy",
                "game_type": 7,
                "is_owner": true,
                "audit_state": "pass",
                "backup_sn": "b1",
                "title": "Before",
                "brief_desc": "Brief",
                "desc": "Desc",
                "display_imgs": ["https://uires.w.163.com/img/img/keep"],
                "need_buy": 0,
                "material": {"items": [{"name": "Icons", "desc": ""}], "inner_version": {"Icons": 1}},
                "wtf": {"accounts": [{"name": "A", "servers": [{"name": "S", "items": ["Role"]}]}]}
            }
        })));
        let state_ref = Arc::clone(&state);
        let server = Server::start(move |req, _| match req.path.split('?').next().unwrap() {
            "/backup/detail" => result(json!({
                "sn": "b2",
                "game_type": 7,
                "is_owner": true,
                "material": {"items": [{"name": "Buttons", "desc": ""}]},
                "wtf": {"accounts": [{"name": "A", "servers": [{"name": "S", "items": ["Role"]}]}]}
            })),
            "/share/list" => result(json!([{"sn": "sh-legacy", "audit_state": "pass"}])),
            "/share/detail" => result(state_ref.lock().unwrap()["detail"].clone()),
            "/share/modify" => {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                let mut s = state_ref.lock().unwrap();
                if s["stale"] == false {
                    let mut detail = body;
                    detail["sn"] = json!("sh-legacy");
                    detail["game_type"] = json!(7);
                    detail["is_owner"] = json!(true);
                    detail["audit_state"] = json!("pass");
                    s["detail"] = detail;
                }
                result(json!({"sn": "sh-legacy"}))
            }
            route => panic!("unexpected DD route: {route}"),
        })
        .await;

        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let journal = dir.path().join("journal");
        let engine = PublishEngine::new(&dd, &journal, &[]).unwrap();

        let mut req = request(
            Resource::Share,
            Action::Update,
            Some("sh-legacy"),
            json!({"backup_sn": "b2", "title": "After"}),
        );
        req.op_id = "op-legacy-dd-share-key".into();
        req.target.project = "7".into();
        let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Unknown);

        // Rewrite submitted.json to the PR #41 (`dd_share`) tag spelling and verify recovery works.
        let submitted_path = std::fs::read_dir(&journal)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path().join("submitted.json"))
            .find(|p| p.is_file())
            .unwrap();
        let raw = std::fs::read_to_string(&submitted_path).unwrap();
        assert!(raw.contains("\"resolved\""));
        let legacy = raw.replacen("\"resolved\"", "\"dd_share\"", 1);
        std::fs::write(&submitted_path, legacy).unwrap();

        // Still Unknown while stale readback persists (must not reject journal).
        assert_eq!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Unknown
        );

        // Once remote converges, resume settles Verified and subsequent status stays readable.
        {
            let mut s = state.lock().unwrap();
            s["detail"]["backup_sn"] = json!("b2");
            s["detail"]["title"] = json!("After");
            s["detail"]["material"] = json!({"items": [{"name": "Buttons", "desc": ""}], "inner_version": {"Buttons": 1}});
        }
        assert_eq!(
            engine.resume(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
        assert_eq!(
            engine.status(&req.op_id).await.unwrap().operation.state,
            State::Verified
        );
    }

    #[tokio::test]
    async fn dd_upload_paths_verify_resolved_media_with_identity_and_artifact() {
        let dir = tempdir().unwrap();
        let zip_bytes = crate::fixture::archive();
        let zip_ref = zip_bytes.clone();
        let zip = dir.path().join("addon.zip");
        let wa_file = dir.path().join("aura.txt");
        let img = dir.path().join("preview.png");
        let logo = dir.path().join("logo.png");
        std::fs::write(&zip, &zip_bytes).unwrap();
        std::fs::write(&wa_file, "!WA:2!UploadMediaTest").unwrap();
        std::fs::write(&img, b"\x89PNG\r\n\x1a\npreview").unwrap();
        std::fs::write(&logo, b"\x89PNG\r\n\x1a\nlogo").unwrap();

        let state = Arc::new(Mutex::new(json!({
            "stale_media": true,
            "plugin_detail": {
                "sn": "pl-up",
                "name": "UploadPlugin",
                "game_type": 7,
                "is_owner": true,
                "logo": "https://uires.w.163.com/img/img/old-logo",
                "detail_imgs": ["https://uires.w.163.com/img/img/keep"],
                "latest_version": {
                    "sn": "ver-1",
                    "version": "1.0.0",
                    "release_type": 1,
                    "file_path": ""
                }
            },
            "wa_detail": {
                "sn": "wa-up",
                "name": "UploadWa",
                "game_type": 7,
                "is_owner": true,
                "version": "1",
                "content": "!WA:2!UploadMediaTest",
                "display_imgs": ["https://uires.w.163.com/img/img/keep"]
            }
        })));
        let state_ref = Arc::clone(&state);
        let grant_seq = AtomicUsize::new(0);
        let server = Server::start(move |req, base| {
            let route = req.path.split('?').next().unwrap();
            match route {
                "/file/upload" => {
                    if req.path.contains("file_type=a19-ui-media") {
                        let n = grant_seq.fetch_add(1, Ordering::SeqCst);
                        result(json!({
                            "url": format!("{base}/put-media/{n}"),
                            "d_url": format!("{base}/media/{n}.png")
                        }))
                    } else {
                        result(json!({
                            "url": format!("{base}/put-addon"),
                            "d_url": format!("{base}/files/addon.zip")
                        }))
                    }
                }
                "/put-addon" => Response::bytes(200, vec![]),
                p if p.starts_with("/put-media/") => Response::bytes(200, vec![]),
                "/files/addon.zip" => Response::bytes(200, zip_ref.clone()),
                "/addon/addon_list" => result(json!([])),
                "/wa/list" => result(json!([])),
                "/addon/create" | "/addon/modify" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    let mut s = state_ref.lock().unwrap();
                    let mut detail = json!({
                        "sn": "pl-up",
                        "name": body["name"],
                        "game_type": 7,
                        "is_owner": true,
                        "logo": body["logo"],
                        "detail_imgs": body["detail_imgs"],
                        "latest_version": {
                            "sn": "ver-2",
                            "version": body["version"],
                            "release_type": 1,
                            "file_path": format!("{base}/files/addon.zip")
                        }
                    });
                    if s["stale_media"] == true {
                        detail["detail_imgs"] = json!(["https://uires.w.163.com/img/img/keep"]);
                    }
                    s["plugin_detail"] = detail;
                    s["plugin_expected_imgs"] = body["detail_imgs"].clone();
                    result(json!({"sn": "pl-up"}))
                }
                "/addon/detail_v2" => result(state_ref.lock().unwrap()["plugin_detail"].clone()),
                "/wa/create" => {
                    let body: Value = serde_json::from_slice(&req.body).unwrap();
                    let mut s = state_ref.lock().unwrap();
                    let mut detail = json!({
                        "sn": "wa-up",
                        "name": body["name"],
                        "game_type": 7,
                        "is_owner": true,
                        "version": body["version"],
                        "content": body["content"],
                        "display_imgs": body["display_imgs"]
                    });
                    if s["stale_media"] == true {
                        detail["display_imgs"] = json!(["https://uires.w.163.com/img/img/keep"]);
                    }
                    s["wa_detail"] = detail;
                    s["wa_expected_imgs"] = body["display_imgs"].clone();
                    result(json!({"sn": "wa-up"}))
                }
                "/wa/detail" => result(state_ref.lock().unwrap()["wa_detail"].clone()),
                route => panic!("unexpected DD route: {route}"),
            }
        })
        .await;

        let dd = Dd::with_endpoint("fixture", &server.url, TestSigner).unwrap();
        let engine = PublishEngine::new(&dd, &dir.path().join("journal"), &[]).unwrap();

        // 1-3: Plugin Create, Plugin Upload, and Plugin Update (with archive) all reject stale images
        // even when name, version, and hosted ZIP bytes match, then verify once merged URLs land.
        for (op_id, action, id, version) in [
            ("op-plugin-create-media", Action::Create, None, "1.0.0"),
            ("op-plugin-upload-media", Action::Upload, None, "1.1.0"),
            (
                "op-plugin-update-archive-media",
                Action::Update,
                Some("pl-up"),
                "1.2.0",
            ),
        ] {
            state.lock().unwrap()["stale_media"] = json!(true);
            let mut req = request(
                Resource::Plugin,
                action,
                id,
                json!({
                    "name": "UploadPlugin",
                    "version": version,
                    "logo_file": logo.to_str().unwrap(),
                    "detail_imgs": ["https://uires.w.163.com/img/img/keep"],
                    "detail_img_files": [img.to_str().unwrap()]
                }),
            );
            req.op_id = op_id.into();
            req.target.project = "7".into();
            req.artifact = Some(zip.clone());
            let Run::Execute(out) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
                panic!("expected execute");
            };
            assert_eq!(out.operation.state, State::Unknown, "{op_id}");

            {
                let mut s = state.lock().unwrap();
                s["stale_media"] = json!(false);
                s["plugin_detail"]["detail_imgs"] = s["plugin_expected_imgs"].clone();
            }
            let settled = engine.status(&req.op_id).await.unwrap();
            assert_eq!(settled.operation.state, State::Verified, "{op_id}");
        }

        // 4: WeakAura Upload also requires resolved media URLs alongside identity and content bytes.
        state.lock().unwrap()["stale_media"] = json!(true);
        let mut wa_upload = request(
            Resource::WeakAura,
            Action::Upload,
            None,
            json!({
                "name": "UploadWa",
                "version": "1",
                "display_imgs": ["https://uires.w.163.com/img/img/keep"],
                "display_img_files": [img.to_str().unwrap()]
            }),
        );
        wa_upload.op_id = "op-wa-upload-media".into();
        wa_upload.target.project = "7".into();
        wa_upload.artifact = Some(wa_file);
        let Run::Execute(out) = engine.run(PlanMode::Execute, &wa_upload).await.unwrap() else {
            panic!("expected execute");
        };
        assert_eq!(out.operation.state, State::Unknown);
        {
            let mut s = state.lock().unwrap();
            s["stale_media"] = json!(false);
            s["wa_detail"]["display_imgs"] = s["wa_expected_imgs"].clone();
        }
        let settled_wa = engine.status(&wa_upload.op_id).await.unwrap();
        assert_eq!(settled_wa.operation.state, State::Verified);
    }
}
