//! NetEase DD publishing, QR login, and readback for the selected author.
#[path = "dd_nep.rs"]
pub mod nep;

use crate::session::{QrPollState, StoredSession};
use reqwest::header::HeaderMap;
use serde_json::Map;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Cursor, Read};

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
use crate::platform::BackupComponentDigest;
use crate::{
    Action, Artifact, Deletion, Operation, PlatformId, PublishError, PublishPlatform,
    PublishRequest, Readback, Receipt, Resource, Submission,
};

pub const ORIGIN: &str = "https://uiapi.w.163.com";
const BACKUP_GROUPS: [&str; 5] = ["known_addon", "unknown_addon", "wtf", "material", "font"];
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
        let header = |key: &str, default: &str| {
            url.query_pairs()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map_or_else(|| default.to_owned(), |(_, v)| v.into_owned())
        };
        let mime = header("Content-Type", ZIP_MIME);
        let acl = header("x-amz-acl", "public-read");
        http::send(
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

    async fn verify(
        &self,
        operation: &Operation,
        sn: &str,
        author_rows: Option<&[Value]>,
    ) -> Result<bool, PublishError> {
        let resource = operation.target.resource;
        let game = &operation.target.project;
        let detail = self.detail(resource, game, sn).await?;
        if !matches_game(&detail, game)
            && !(resource == Resource::Share
                && detail["game_type"].is_null()
                && detail["game_types"].is_null())
        {
            return Ok(false);
        }
        if resource == Resource::Backup {
            return Ok(operation.finalizing
                && backup_components_match(&detail, operation.backup_components.as_ref())
                && backup_projection(&detail).is_some_and(|projection| {
                    let expected = operation.evidence.as_ref();
                    expected == Some(&http::fingerprint(&projection))
                        || expected == Some(&http::fingerprint(&projection["groups"]))
                })
                && self
                    .backup_rows()
                    .await?
                    .iter()
                    .any(|row| identifier(&row["sn"]).as_deref() == Some(sn)));
        }
        let mut fields = detail
            .as_object()
            .cloned()
            .ok_or_else(|| protocol("invalid DD detail"))?;
        if resource == Resource::Plugin {
            project_latest(&mut fields);
            if number(&detail["status"]) == Some(3)
                && fields.get("detail_url").is_none_or(Value::is_null)
            {
                if operation.action == Action::Update
                    || !operation.finalizing
                    || operation.evidence.is_none()
                {
                    return Ok(false);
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
                    return Ok(false);
                }
                let versions = self
                    .call(
                        "/addon/addon_versions",
                        &[("sn", sn), ("game_type", game), ("page", "1")],
                        None,
                    )
                    .await?;
                // Review hides latest_version until approval. A version row proves submission visibility.
                return Ok(items(&versions["result"])?.iter().any(|version| {
                    let mut published = fields.clone();
                    for key in ["version", "release_type", "game_versions"] {
                        if let Some(v) = version.get(key).filter(|v| !v.is_null()) {
                            published.insert(key.into(), v.clone());
                        }
                    }
                    evidence_matches(operation, &Value::Object(published))
                }));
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
            if detail["audit_state"] == "not_ready"
                || !rows.iter().any(|row| {
                    resource_id(row).ok().as_deref() == Some(sn)
                        && row["audit_state"] != "not_ready"
                })
            {
                return Ok(false);
            }
        }
        let fields = Value::Object(fields);
        if !evidence_matches(operation, &fields) {
            return Ok(false);
        }
        let Some(digest) = &operation.artifact else {
            return Ok(operation.evidence.is_some());
        };
        match resource {
            Resource::Plugin => {
                let path =
                    if let Some(path) = fields["detail_url"].as_str().filter(|s| !s.is_empty()) {
                        Some(path.to_owned())
                    } else {
                        let versions = self
                            .call(
                                "/addon/addon_versions",
                                &[("sn", sn), ("game_type", game), ("page", "1")],
                                None,
                            )
                            .await?;
                        let want_sn = detail["latest_version"]["sn"]
                            .as_str()
                            .filter(|s| !s.is_empty());
                        let want_version = fields["version"].as_str().filter(|s| !s.is_empty());
                        items(&versions["result"])?
                            .iter()
                            .find(|row| {
                                want_sn.is_some_and(|id| row["sn"].as_str() == Some(id))
                                    || want_sn.is_none()
                                        && want_version
                                            .is_some_and(|v| row["version"].as_str() == Some(v))
                            })
                            .and_then(|row| row["file_path"].as_str())
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    };
                let Some(path) = path else {
                    return Ok(false);
                };
                let url = self.storage(&json!(path))?;
                if url.query().is_some() {
                    return Err(protocol("DD readback requires a stable archive URL"));
                }
                http::matches_bytes(self.http.client.get(url), digest).await
            }
            Resource::WeakAura => {
                let text = fields["content"].as_str().unwrap_or("");
                if !text.is_empty() {
                    Ok(blake3::hash(text.as_bytes()).to_hex().as_str() == digest.blake3)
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
                    Ok(rows
                        .iter()
                        .any(|row| resource_id(row).ok().as_deref() == Some(sn)))
                } else {
                    Ok(false)
                }
            }
            _ => Ok(false),
        }
    }

    async fn correlate(
        &self,
        operation: &Operation,
        baseline: &[String],
    ) -> Result<Option<Receipt>, PublishError> {
        let rows = self
            .author_rows(operation.target.resource, &operation.target.project)
            .await?;
        let previous: HashSet<_> = baseline.iter().map(String::as_str).collect();
        let mut found = None;
        for row in &rows {
            let id = resource_id(row)?;
            if !previous.contains(id.as_str()) && self.verify(operation, &id, Some(&rows)).await? {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some(Receipt { remote_id: id });
            }
        }
        Ok(found)
    }

    async fn submit_backup(
        &self,
        submission: &Submission<'_>,
        archive: &Artifact,
    ) -> Result<Receipt, PublishError> {
        let backup = backup_bundle(archive)?;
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
                let bundle =
                    backup_bundle(artifact.ok_or_else(|| input("missing DD backup artifact"))?)?;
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
            let projection = backup_projection(&backup_bundle(artifact?).ok()?.manifest)?;
            return Some(http::fingerprint(if projection["name"] == "" {
                &projection["groups"]
            } else {
                &projection
            }));
        }
        let mut fields = object(&request.metadata).ok()?.clone();
        match request.target.resource {
            Resource::Plugin => {
                project_latest(&mut fields);
                if let Some(v) = fields.get_mut("release_type") {
                    *v = json!(release_type(v).ok()?);
                }
                if let Some(v) = fields.get_mut("vip_levels")
                    && v.is_null()
                {
                    *v = json!([]);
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
                share_selections(&mut fields).ok()?;
                if let Some(v) = fields.get_mut("need_buy") {
                    *v = json!(share_price_flag(v).ok()?);
                }
                for key in SHARE_GROUPS {
                    if let Some(v) = fields.get_mut(key) {
                        *v = normalize_share_group(v)?;
                    }
                }
                if let Some(v) = fields.get_mut("wtf") {
                    *v = normalize_share_wtf(v)?;
                }
            }
            _ => return None,
        }
        fields.remove("game_type");
        let keys = fields.keys().collect::<Vec<_>>();
        Some(json!({"fields":keys,"hash": http::fingerprint(&json!(fields))}).to_string())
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
        let mut fields = if let Some(sn) = sn {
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
            object(&detail)?.clone()
        } else {
            Map::new()
        };
        let prior_version = fields.get("version").cloned();
        if resource == Resource::Plugin {
            project_latest(&mut fields);
        }
        fields.extend(patch.clone());
        let mut grant = None;
        match resource {
            Resource::Plugin => {
                project_latest(&mut fields);
                if sn.is_none() {
                    fields
                        .entry("second_category_ids")
                        .or_insert_with(|| json!([]));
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
                } else if !fields.get("detail_url").is_some_and(non_blank)
                    || !fields.get("version").is_some_and(non_blank)
                {
                    return Err(PublishError::Pending(
                        "DD has no current archive and version for a metadata edit".into(),
                    ));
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
                share_form(&mut fields)?;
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
        let baseline = if sn.is_none() {
            let ids = self
                .author_rows(resource, game)
                .await?
                .iter()
                .map(resource_id)
                .collect::<Result<Vec<_>, _>>()?;
            submission.claim_with_evidence(SubmissionEvidence::Baseline(ids.clone()))?;
            Some(ids)
        } else {
            submission.claim()?;
            None
        };
        if let Some((url, bytes)) = grant {
            self.put(url, bytes).await?;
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
        if let Some(receipt) = receipt {
            return Ok(if self.verify(operation, &receipt.remote_id, None).await? {
                Readback::Verified(receipt.clone())
            } else {
                Readback::Pending
            });
        }
        if operation.finalizing
            && let Some(ids) = &operation.baseline
        {
            return Ok(self
                .correlate(operation, ids)
                .await?
                .map_or(Readback::Pending, Readback::Verified));
        }
        Ok(Readback::Pending)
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
        if operation.target.resource == Resource::Backup {
            let (raw, _) = self
                .raw_call("/backup/detail", &[("sn", &receipt.remote_id)], None)
                .await?;
            if !backup_detail_absent(&raw, &receipt.remote_id) {
                return Ok(Readback::Pending);
            }
        }
        Ok(Readback::Deleted)
    }
}

fn backup_detail_absent(raw: &http::RawResponse, id: &str) -> bool {
    let value = raw.json().unwrap_or(Value::Null);
    let detail = &value["result"];
    if raw.status == 404 {
        return detail.is_null();
    }
    if !(200..300).contains(&raw.status) {
        return false;
    }
    if detail.is_null() {
        let message = value["msg"].as_str().unwrap_or("").trim();
        let code = value["code"]
            .as_i64()
            .or_else(|| value["code"].as_str()?.parse().ok());
        return code == Some(404)
            || (code.is_some_and(|code| !matches!(code, 0 | 401 | 403 | 409))
                && (message.eq_ignore_ascii_case("backup not found")
                    || matches!(message, "备份不存在" | "备份已删除")));
    }
    number(&value["code"]) == Some(0)
        && identifier(&detail["sn"]).as_deref() == Some(id)
        && detail["deleted"] == true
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
            if let Some(v) = latest.get(key).filter(|v| !v.is_null()) {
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

fn validate_share_fields(fields: &Map<String, Value>, required: bool) -> Result<(), PublishError> {
    for key in ["backup_sn", "title", "brief_desc", "desc"] {
        if (required || fields.contains_key(key)) && !fields.get(key).is_some_and(non_blank) {
            return Err(input(&format!("DD share requires {key}")));
        }
    }
    if (required || fields.contains_key("display_imgs"))
        && !fields
            .get("display_imgs")
            .and_then(Value::as_array)
            .is_some_and(|v| (1..=8).contains(&v.len()) && v.iter().all(non_blank))
    {
        return Err(input("DD share requires one to eight display_imgs"));
    }
    Ok(())
}

fn share_form(fields: &mut Map<String, Value>) -> Result<(), PublishError> {
    validate_share_fields(fields, true)?;
    let paid = fields
        .get("need_buy")
        .map(share_price_flag)
        .transpose()?
        .unwrap_or(0);
    fields.insert("need_buy".into(), json!(paid));
    for key in SHARE_GROUPS.into_iter().chain(["wtf"]) {
        fields.entry(key).or_insert_with(|| json!({}));
    }
    share_selections(fields)
}

fn share_selections(fields: &mut Map<String, Value>) -> Result<(), PublishError> {
    if fields.get("wtf").is_some_and(Value::is_null) {
        fields.insert("wtf".into(), json!({}));
    }
    for key in SHARE_GROUPS {
        let Some(group) = fields.get_mut(key) else {
            continue;
        };
        if group.is_null() {
            *group = json!({});
        }
        let group = group
            .as_object_mut()
            .ok_or_else(|| input("invalid DD share component"))?;
        if !group.entry("items").or_insert_with(|| json!([])).is_array()
            || !group
                .entry("inner_version")
                .or_insert_with(|| json!({}))
                .is_object()
        {
            return Err(input("invalid DD share items or inner_version"));
        }
    }
    if let Some(wtf) = fields.get_mut("wtf") {
        let group = wtf
            .as_object_mut()
            .ok_or_else(|| input("invalid DD share wtf selection"))?;
        if !group
            .entry("accounts")
            .or_insert_with(|| json!([]))
            .is_array()
        {
            return Err(input("invalid DD share wtf accounts"));
        }
    }
    if fields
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

fn evidence_matches(op: &Operation, fields: &Value) -> bool {
    let Some(evidence) = op.evidence.as_deref() else {
        return op.artifact.is_some();
    };
    if !evidence.starts_with('{') {
        let Some(mut identity) = metadata_projection(fields) else {
            return false;
        };
        if http::fingerprint(&identity) == evidence {
            return true;
        }
        if op.target.resource == Resource::WeakAura
            && op.action == Action::Upload
            && let Ok(version) = wa_version(&identity["version"], op.action)
        {
            // Legacy journals fingerprinted "1.0", while the DD form now sends "1".
            for spelling in [version.clone(), format!("{version}.0")] {
                identity["version"] = json!(spelling);
                if http::fingerprint(&identity) == evidence {
                    return true;
                }
            }
        }
        return false;
    }
    let Ok(saved) = serde_json::from_str::<Value>(evidence) else {
        return false;
    };
    let Some(keys) = saved["fields"].as_array() else {
        return false;
    };
    let mut projection = Map::new();
    for key in keys {
        let Some(key) = key.as_str() else {
            return false;
        };
        let normalized = match (op.target.resource, key) {
            (Resource::Plugin, "vip_levels") => match fields.get(key) {
                None | Some(Value::Null) => Some(json!([])),
                Some(v) => Some(v.clone()),
            },
            _ => {
                let Some(v) = fields.get(key) else {
                    return false;
                };
                match (op.target.resource, key) {
                    (Resource::WeakAura, "version") => {
                        wa_version(v, op.action).ok().map(Value::String)
                    }
                    (Resource::Share, "need_buy") => share_price_flag(v).ok().map(Value::from),
                    (Resource::Share, k) if SHARE_GROUPS.contains(&k) => normalize_share_group(v),
                    (Resource::Share, "wtf") => normalize_share_wtf(v),
                    _ => Some(v.clone()),
                }
            }
        };
        let Some(v) = normalized else { return false };
        projection.insert(key.into(), v);
    }
    saved["hash"].as_str() == Some(&http::fingerprint(&Value::Object(projection)))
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

struct BackupBundle {
    manifest: Value,
    groups: Vec<(&'static str, Vec<u8>)>,
    components: BTreeMap<String, BackupComponentDigest>,
}

fn backup_bundle(artifact: &Artifact) -> Result<BackupBundle, PublishError> {
    archive::check(artifact)?;
    let invalid = || input("invalid DD backup manifest or component archive");
    let mut zip = zip::ZipArchive::new(Cursor::new(artifact.bytes())).map_err(|_| invalid())?;
    let manifest = {
        let mut raw = Vec::new();
        zip.by_name("manifest.json")
            .map_err(|_| invalid())?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut raw)
            .map_err(|_| invalid())?;
        if raw.len() > 1024 * 1024 {
            return Err(invalid());
        }
        serde_json::from_slice::<Value>(&raw).map_err(|_| invalid())?
    };
    if manifest["name"]
        .as_str()
        .is_some_and(|name| name.chars().count() > 14)
    {
        return Err(input("DD backup name exceeds 14 characters"));
    }
    if game_type(&manifest).is_none() || backup_projection(&manifest).is_none() {
        return Err(invalid());
    }
    let mut groups = Vec::new();
    let mut components = BTreeMap::new();
    let mut remaining = 300 * 1024 * 1024;
    for group in BACKUP_GROUPS {
        let spec = manifest
            .get(group)
            .filter(|item| item.is_object())
            .ok_or_else(invalid)?;
        let size = number(&spec["size"]).ok_or_else(invalid)?;
        if size == 0 {
            components.insert(
                group.into(),
                BackupComponentDigest {
                    size,
                    md5: String::new(),
                },
            );
            continue;
        }
        if size > remaining {
            return Err(invalid());
        }
        remaining -= size;
        let mut bytes = Vec::new();
        zip.by_name(&format!("{group}.zip"))
            .map_err(|_| invalid())?
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        let md5 = hex::encode(Md5::digest(&bytes));
        if bytes.len() as u64 != size
            || spec["md5"]
                .as_str()
                .is_none_or(|hash| !hash.eq_ignore_ascii_case(&md5))
        {
            return Err(invalid());
        }
        archive::check_bytes(&bytes)?;
        components.insert(group.into(), BackupComponentDigest { size, md5 });
        groups.push((group, bytes));
    }
    if groups.is_empty() || zip.len() != groups.len() + 1 {
        return Err(invalid());
    }
    Ok(BackupBundle {
        manifest,
        groups,
        components,
    })
}

fn backup_components_match(
    value: &Value,
    components: Option<&BTreeMap<String, BackupComponentDigest>>,
) -> bool {
    BACKUP_GROUPS.into_iter().all(|group| {
        let reported = &value[group];
        let expected = components.and_then(|components| components.get(group));
        reported
            .get("size")
            .is_none_or(|size| expected.is_some_and(|expected| number(size) == Some(expected.size)))
            && reported.get("md5").is_none_or(|md5| {
                expected.is_some_and(|expected| {
                    md5.as_str()
                        .is_some_and(|md5| md5.eq_ignore_ascii_case(&expected.md5))
                })
            })
    })
}

fn backup_projection(value: &Value) -> Option<Value> {
    let mut groups = serde_json::Map::new();
    for group in BACKUP_GROUPS {
        let key = if group == "wtf" { "accounts" } else { "items" };
        let entries = match value.get(group) {
            None | Some(Value::Null) => Vec::new(),
            Some(group_obj) => match group_obj.get(key) {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => items.clone(),
                _ => return None,
            },
        };
        groups.insert(group.into(), Value::Array(entries));
    }
    let name = value["name"].as_str()?;
    Some(json!({"groups": groups, "name": name}))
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
        format!(
            "DD HTTP {} ({media}, {classification}, {} bytes)",
            raw.status,
            raw.body.len()
        )
    };
    let transient = matches!(raw.status, 408 | 409 | 425 | 429 | 499 | 500..=599);
    if transient {
        return Err(PublishError::Pending(diagnostic()));
    }
    let Some(reply) = parsed else {
        return Err(if write {
            PublishError::Pending(diagnostic())
        } else if (400..500).contains(&raw.status) {
            PublishError::Rejected(diagnostic())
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
    ) -> Result<(QrPollState, Option<String>), PublishError> {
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
        let response = http::json(req).await?;
        let state = match number(&response["retCode"]) {
            Some(408) => QrPollState::Waiting,
            Some(409) => QrPollState::Scanned,
            Some(404 | 406 | 500) => QrPollState::Expired {
                reason: "DD QR challenge expired".into(),
            },
            Some(200) => {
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
                for _ in 0..5 {
                    let reply = http::response(self.qr.client.get(url.clone())).await?;
                    let redirect = reply.status().is_redirection();
                    if !redirect && !reply.status().is_success() {
                        return Err(protocol("DD QR cookie exchange failed"));
                    }
                    for header in reply.headers().get_all("set-cookie") {
                        if let Some(value) = header
                            .to_str()
                            .ok()
                            .and_then(|s| s.split(';').next())
                            .and_then(|s| s.trim().strip_prefix("NTES_YD_SESS="))
                            .filter(|s| valid_cookie(s))
                        {
                            return Ok((QrPollState::Confirmed, Some(value.to_owned())));
                        }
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
                return Err(protocol("DD QR confirmation omitted its session cookie"));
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
        ntes_yd_sess: &str,
        signer: &dyn DdSigner,
    ) -> Result<StoredSession, PublishError> {
        let ts = self.server_time().await?;
        self.exchange_at(ntes_yd_sess, signer, ts).await
    }

    async fn exchange_at(
        &self,
        session: &str,
        signer: &dyn DdSigner,
        ts: u64,
    ) -> Result<StoredSession, PublishError> {
        if !valid_cookie(session) {
            return Err(input("invalid DD session cookie"));
        }
        let url = self.api.route("/login/dflogin");
        let time = ts.to_string();
        let signed = signer.sign_with_session(&url, None, "", &time)?;
        let cookie = format!("NTES_YD_SESS={session}");
        let req = signed_request(
            &self.api,
            &url,
            &signed,
            Method::GET,
            &[
                ("cookie", &cookie),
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
            ntes_yd_sess: session.into(),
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
    async fn dd_share_modify_readback_and_delete_after_review() {
        let reviewing = Arc::new(AtomicBool::new(true));
        let pending = reviewing.clone();
        let state = Mutex::new(
            json!({"sn":"share","game_type":10001,"backup_sn":"backup","title":"Before","brief_desc":"brief","desc":"desc","display_imgs":["https://test.invalid/image"],"need_buy":0,"known_wa":{"items":[{"uid":"kept"}],"inner_version":{}}}),
        );
        let deleted = AtomicBool::new(false);
        let server=Server::start(move |req,_|match req.path.split('?').next().unwrap() {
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
            json!({"sn":"addon","game_types":[10001],"name":"Before","extension":{"value":7},"latest_version":{"file_path":"https://uires.w.163.com/addon.zip","version":"4.1","release_type":2,"game_versions":["12.1"]}}),
        );
        let deleted = AtomicBool::new(false);
        let server = Server::start(move |req, _| match req.path.split('?').next().unwrap() {
            "/addon/detail_v2" => result(saved.lock().unwrap().clone()),
            "/addon/modify" => {
                let v: Value = serde_json::from_slice(&req.body).unwrap();
                assert_eq!(v["extension"], json!({"value":7}));
                assert_eq!(v["detail_url"], "https://uires.w.163.com/addon.zip");
                assert_eq!(v["version"], "4.1");
                assert_eq!(v["release_type"], 3);
                assert_eq!(v["game_versions"], json!(["12.1"]));
                assert_eq!(v["sn"], "addon");
                assert!(v.get("latest_version").is_none());
                let mut existing = saved.lock().unwrap();
                existing["name"] = v["name"].clone();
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
            json!({"name":"After","release_type":"alpha"}),
        );
        let Run::Execute(outcome) = engine.run(PlanMode::Execute, &req).await.unwrap() else {
            panic!("expected execute")
        };
        assert_eq!(outcome.operation.state, State::Verified);
        assert_eq!(server.count("GET", "/file/upload"), 0);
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
                    "/backup/detail"
                        if deleted.load(Ordering::SeqCst)
                            && !remote_matches.load(Ordering::SeqCst) =>
                    {
                        Response::bytes(404, vec![])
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
                    "/backup/list" if deleted.load(Ordering::SeqCst) => result(json!([])),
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
            json!({"vip_levels": [], "detail_imgs": ["https://uires.w.163.com/img1.png"]}),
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
}
