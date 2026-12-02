//! ModUs Creator releases, project checks and reference-checked backup changes.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::PathBuf;

use reqwest::header::{AUTHORIZATION, HeaderValue};
use reqwest::{Method, Response, StatusCode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zip::write::SimpleFileOptions;

use super::archive;
use super::http::{
    self, Credential, Http, PageCoverage, identifier, input, number, positive, protocol, secret,
};
use crate::engine::load_artifact;
use crate::metadata::{Fields, MODUS_PROJECT_FIELDS, integer, non_blank, non_empty_array};
use crate::{
    Action, Artifact, Deletion, Operation, PlatformId, PublishError, PublishPlatform,
    PublishRequest, Readback, Receipt, Resource, Submission,
};

const ORIGIN: &str = "https://app.modus.cool";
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
    /// ModUs server identifier (for example `wow_retail`, `wow_classic`, `wow_classic_era`,
    /// `wow_classic_cata`, `wow_classic_titan`, `wow_anniversary`, or `wow_forever`).
    pub server: String,
}

/// ZIP details sent with a prepared add-on release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ZipMetadata {
    pub toc_version: String,
    pub unzip_size: u64,
}

/// ModUs Creator or backup client with caller-supplied account authorization.
pub struct Modus {
    http: Http,
    token: Credential,
    device: Option<String>,
    binding: String,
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
            token: Box::new(token),
            device: device.map(str::to_owned),
            binding,
        })
    }

    async fn response(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        build: Option<u64>,
    ) -> Result<Response, PublishError> {
        let token = secret(&self.token)?;
        let authorized = token
            .to_str()
            .map_err(|_| PublishError::Capability("invalid ModUs authorization".into()))?;
        let value =
            if self.device.is_none() && !authorized.to_ascii_lowercase().starts_with("bearer ") {
                format!("Bearer {authorized}")
            } else {
                authorized.to_owned()
            };
        let mut value = HeaderValue::from_str(&value).map_err(|_| input("invalid ModUs token"))?;
        value.set_sensitive(true);
        let mut request = self
            .http
            .client
            .request(method, self.http.route(&format!("/api/{path}")))
            .header(AUTHORIZATION, value);
        if let Some(device) = &self.device {
            request = request.header("X-Device-Id", device);
        }
        if let Some(build) = build {
            request = request.header("X-Server-Type", build.to_string());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        http::response(request).await
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        build: Option<u64>,
    ) -> Result<Value, PublishError> {
        let reply = self.response(method, path, body, build).await?;
        let response = http::json_body(http::require_success(reply)?).await?;
        match number(&response["code"]) {
            Some(408 | 409 | 425 | 429 | 500..=599) => {
                return Err(PublishError::Pending(
                    "ModUs outcome awaits readback".into(),
                ));
            }
            Some(400..=499) => {
                return Err(PublishError::Rejected("ModUs rejected the request".into()));
            }
            _ if response["success"] == false => {
                return Err(PublishError::Rejected("ModUs rejected the request".into()));
            }
            _ => {}
        }
        Ok(response.get("data").cloned().unwrap_or(response))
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
        if !positive(id) || build > 4 || name.trim().is_empty() {
            return Err(input("invalid ModUs backup selection"));
        }
        let value = self.backup_detail(id, build).await?;
        let current = value["backupName"]
            .as_str()
            .or_else(|| value["name"].as_str())
            .ok_or_else(|| protocol("ModUs backup name is missing"))?;
        Ok(current != name)
    }

    async fn backup_ids(&self, build: u64) -> Result<HashSet<String>, PublishError> {
        let value = self
            .call(Method::GET, "system/user/backup/list", None, Some(build))
            .await?;
        let rows = rows(&value)?;
        let mut ids = HashSet::new();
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

    async fn backup_references(&self, backup: &str) -> Result<(), PublishError> {
        let mut associations = BTreeMap::new();
        for build in 0..5 {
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
                    .map(|row| record_id(row, &["id", "shareId"]))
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
                        let id = record_id(detail, &["id", "shareId"])?;
                        if !expected.remove(&id) {
                            return Err(protocol(
                                "ModUs share detail did not match the original page",
                            ));
                        }
                        let target = record_id(detail, &["backupId"])?;
                        if target == backup {
                            return Err(PublishError::Rejected(
                                "ModUs backup has a public share".into(),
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

    async fn submit_release(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: &Artifact,
    ) -> Result<Receipt, PublishError> {
        let project = &request.target.project;
        let artifact_metadata = inspect_zip(artifact)?;
        let digest = submission
            .operation()
            .artifact
            .as_ref()
            .ok_or_else(|| protocol("missing release fingerprint"))?;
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
        body["projectId"] = json!(
            project
                .parse::<u64>()
                .map_err(|_| input("invalid ModUs project ID"))?
        );
        body["fileId"] = json!(
            id.parse::<u64>()
                .map_err(|_| input("invalid ModUs file ID"))?
        );
        body["path"] = json!(format!("modus/wow/addons/{project}/files/{id}.zip"));
        body["md5"] = json!(digest.md5);
        body["zipSize"] = json!(digest.bytes);
        body["unzipSize"] = json!(artifact_metadata.unzip_size);
        body["tocVersion"] = json!(artifact_metadata.toc_version);
        let path = if request.action == Action::Update {
            submission.claim()?;
            "game/data/author/project/file/update"
        } else {
            "game/data/author/project/upload"
        };
        submission.remember(&receipt)?;
        self.call(Method::POST, path, Some(&body), None).await?;
        // Metadata is already committed. A rejected grant or PUT cannot undo it.
        let partial = |error| {
            PublishError::Pending(format!(
                "ModUs file metadata committed; storage awaits readback: {error}"
            ))
        };
        let grant = self
            .call(
                Method::GET,
                &format!("game/data/author/project/file/upload/signature/{project}/{id}"),
                None,
                None,
            )
            .await
            .map_err(partial)?;
        let signed = grant
            .as_str()
            .or_else(|| grant["signedUrl"].as_str())
            .ok_or_else(|| protocol("ModUs upload grant omitted its URL"))?;
        let signed = self.http.storage_url(signed, STORAGE)?;
        http::send(
            self.http
                .client
                .put(signed)
                .header("Content-Type", "application/zip")
                .body(artifact.bytes().to_vec()),
        )
        .await
        .map_err(partial)?;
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
            (Resource::Plugin, Action::Upload | Action::Update, Some(artifact)) => {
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
                if let Err(err) = inspect_zip(artifact) {
                    problems.push(err.to_string());
                }
                if let Err(err) = Fields::new("ModUs release metadata", &request.metadata)
                    .required("version", "non-blank string", non_blank)
                    .required(
                        "type",
                        "non-negative integer (1 = release, 2 = beta, 3 = alpha)",
                        integer,
                    )
                    .required(
                        "supportedGameVersionsReqs",
                        "non-empty array of {\"gameVersion\": non-empty string, \"server\": \
                         non-empty string}",
                        non_empty_array(game_version),
                    )
                    .optional("changelog", "string", Value::is_string)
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
                    "ModUs supports plugin upload or update with a ZIP artifact, project create \
                     or update without an artifact, and backup update (rename) without an \
                     artifact; got resource {resource}, action {action}, {} artifact",
                    if artifact.is_some() { "with" } else { "no" }
                )));
            }
        }
        Ok(vec![
            "explicit ModUs publishing credential".into(),
            "access to selected resource and any referenced storage".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, _artifact: Option<&Artifact>) -> Option<String> {
        let hashes: BTreeMap<_, _> = request
            .metadata
            .as_object()?
            .iter()
            .map(|(key, field)| (key, http::fingerprint(field)))
            .collect();
        serde_json::to_string(&hashes).ok()
    }

    fn preflight(&self, _request: &PublishRequest) -> Result<(), PublishError> {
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
            Resource::Plugin => {
                self.submit_release(
                    submission,
                    request,
                    artifact.ok_or_else(|| input("missing ModUs ZIP"))?,
                )
                .await
            }
            Resource::Project => {
                let mut body = request.metadata.clone();
                let previous_id = request.target.id.as_ref();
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
            Resource::WeakAura => Err(input("unsupported ModUs publishing resource")),
        }
    }

    async fn readback(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<Readback, PublishError> {
        let Some(receipt) = receipt else {
            return Ok(Readback::Pending);
        };
        let id = &receipt.remote_id;
        let fields: BTreeMap<String, String> =
            serde_json::from_str(operation.evidence.as_deref().unwrap_or("{}"))
                .map_err(|_| protocol("invalid original ModUs readback fields"))?;
        if fields.keys().any(|key| {
            matches!(
                key.as_str(),
                "imagesOps" | "screenshotBase64sReqs" | "images"
            )
        }) {
            // Project detail does not provide a reliable image-byte readback.
            return Ok(Readback::Pending);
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
                    || identifier(&detail["projectId"]).as_ref() != Some(&operation.target.project)
                {
                    return Ok(Readback::Pending);
                }
                let path = detail["path"]
                    .as_str()
                    .ok_or_else(|| protocol("ModUs release omitted its archive path"))?;
                let owned;
                let raw = if path.contains("://") {
                    path
                } else {
                    owned = format!("https://cdn.modus.cool/{}", path.trim_start_matches('/'));
                    &owned
                };
                let url = self.http.storage_url(raw, &["cdn.modus.cool"])?;
                let Some(digest) = &operation.artifact else {
                    return Ok(Readback::Pending);
                };
                if url.query().is_some()
                    || !http::matches_bytes(self.http.client.get(url), digest).await?
                {
                    return Ok(Readback::Pending);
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
                    return Ok(Readback::Pending);
                }
                value
            }
            Resource::Backup => {
                self.backup_detail(id, build(&operation.target.project)?)
                    .await?
            }
            Resource::WeakAura => return Ok(Readback::Pending),
        };
        let matches = fields.iter().all(|(key, digest)| {
            let alias = match key.as_str() {
                "supportedGameVersionsReqs" => "supportedGameVersions",
                "backupName" => "name",
                _ => key,
            };
            value
                .get(key)
                .or_else(|| value.get(alias))
                .is_some_and(|field| &http::fingerprint(field) == digest)
        });
        Ok(if matches {
            Readback::Verified(receipt.clone())
        } else {
            Readback::Pending
        })
    }

    async fn check_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<(), PublishError> {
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
        self.call(
            Method::DELETE,
            &format!("system/user/backup/delete/{}", receipt.remote_id),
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
        let build = build(&operation.target.project)?;
        let ids = self.backup_ids(build).await?;
        if ids.contains(&receipt.remote_id) {
            return Ok(Readback::Pending);
        }
        let reply = self
            .response(
                Method::GET,
                &format!("system/user/backup/detail/{}", receipt.remote_id),
                None,
                Some(build),
            )
            .await?;
        if reply.status() == StatusCode::NOT_FOUND {
            return Ok(Readback::Deleted);
        }
        if reply.status().is_success()
            && number(&http::json_body(reply).await?["code"]) == Some(404)
        {
            return Ok(Readback::Deleted);
        }
        Ok(Readback::Pending)
    }
}

fn game_version(value: &Value) -> bool {
    value.as_object().is_some_and(|fields| {
        fields.len() == 2
            && ["gameVersion", "server"].iter().all(|key| {
                fields
                    .get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty())
            })
    })
}

fn rows(value: &Value) -> Result<&Vec<Value>, PublishError> {
    value
        .as_array()
        .or_else(|| {
            ["rows", "list", "records"]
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
        .filter(|build| *build < 5 && build.to_string() == value)
        .ok_or_else(|| input("ModUs backup target.project must be the build number 0-4"))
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
        if entry.is_dir()
            || !filename.ends_with(".toc")
            || (!base_toc && flavor_group(filename) != folder)
        {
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
            if key.trim().eq_ignore_ascii_case("Interface") {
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
        toc_version: expected
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(","),
        unzip_size,
    })
}

fn flavor_group(name: &str) -> String {
    let stem = name.strip_suffix(".toc").unwrap_or(name);
    if let Some((base, flavor)) = stem.rsplit_once('_')
        && matches!(
            flavor,
            "mainline" | "vanilla" | "classic" | "bcc" | "tbc" | "wrath" | "cata" | "mists"
        )
    {
        return base.to_owned();
    }
    stem.to_owned()
}
