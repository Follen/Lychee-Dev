//! Heybox workshop publishing, COS upload and complete pagination.

use std::collections::HashSet;

use reqwest::Method;
use reqwest::header::{COOKIE, HeaderValue};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::archive;
use super::cos::{self, CosObject, TemporaryCredential};
use super::http::{self, Http, identifier, input, positive, protocol, required_id};
use crate::metadata::{Fields, integer, non_blank, non_empty_array};
use crate::{
    Action, Artifact, Deletion, Operation, PlatformId, PublishError, PublishPlatform,
    PublishRequest, Readback, Receipt, Resource, Submission,
};

const ORIGIN: &str = "https://workshopapi.xiaoheihe.cn";
const VERSIONS: &str = "/wow/open_platform/module_version/list/";
const VERSION_LIMIT: usize = 100;
const BACKUPS: &str = "/wow/get_user_configuration_backup_list/";
const SHARE_LIMIT: usize = 20;

/// Request authorization supplied by an explicitly configured Heybox session provider.
#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Authorization {
    pub cookie: String,
    pub query: Vec<(String, String)>,
}

impl std::fmt::Debug for Authorization {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Authorization")
            .finish_non_exhaustive()
    }
}

type Authorize = dyn Fn(&str) -> Result<Authorization, PublishError> + Send + Sync;

/// Blackbox workshop client with an explicit authorization provider.
pub struct Blackbox {
    http: Http,
    authorize: Box<Authorize>,
    binding: String,
}

impl Blackbox {
    /// Select the workshop origin or a literal loopback endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error if the endpoint or account is invalid.
    pub fn with_endpoint(
        account: &str,
        origin: &str,
        authorize: impl Fn(&str) -> Result<Authorization, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        let http = Http::new(origin, "workshopapi.xiaoheihe.cn")?;
        let binding = http.binding(account)?;
        Ok(Self {
            http,
            authorize: Box::new(authorize),
            binding,
        })
    }

    /// Use the fixed workshop origin with an explicitly selected account.
    ///
    /// # Errors
    ///
    /// Returns an error if the account or HTTP configuration is invalid.
    pub fn new(
        account: &str,
        authorize: impl Fn(&str) -> Result<Authorization, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        Self::with_endpoint(account, ORIGIN, authorize)
    }

    async fn call(
        &self,
        method: Method,
        route: &str,
        query: &[(&str, &str)],
        form: Option<&Value>,
    ) -> Result<Value, PublishError> {
        let authorization = (self.authorize)(route)?;
        let mut cookie = HeaderValue::from_str(&authorization.cookie)
            .map_err(|_| input("invalid Blackbox authorization header"))?;
        if cookie.is_empty() {
            return Err(PublishError::Capability(
                "Blackbox authorization is missing".into(),
            ));
        }
        cookie.set_sensitive(true);
        if authorization
            .query
            .iter()
            .any(|(key, _)| query.iter().any(|(used, _)| key == used))
        {
            return Err(input(
                "Blackbox authorization overlaps operation parameters",
            ));
        }
        let builder = self
            .http
            .client
            .request(method, self.http.route(route))
            .header(COOKIE, cookie)
            .query(&authorization.query)
            .query(query);
        let builder = if let Some(form) = form {
            builder.form(form)
        } else {
            builder
        };
        let value = http::json(builder).await?;
        match value.get("status").and_then(Value::as_str) {
            Some("ok") => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
            Some(status) if !status.is_empty() => Err(PublishError::Rejected(
                "Blackbox rejected the request".into(),
            )),
            _ => Err(protocol("missing Blackbox business status")),
        }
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

    async fn check_backup_refs(&self, branch: &str, backup: &str) -> Result<(), PublishError> {
        let mut seen = HashSet::new();
        let mut total = None;
        for _ in 0..1000 {
            let offset = seen.len().to_string();
            let limit = SHARE_LIMIT.to_string();
            let response = self
                .call(
                    Method::POST,
                    "/wow/v2/share/list/",
                    &[
                        ("strappid", branch),
                        ("offset", &offset),
                        ("limit", &limit),
                        ("sort_by", "weekDownloadNum"),
                        ("my_publish", "1"),
                    ],
                    None,
                )
                .await?;
            let rows = response["shares"].as_array().ok_or_else(invalid_page)?;
            if rows.len() > SHARE_LIMIT {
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
                    Ok(())
                } else {
                    Err(invalid_page())
                };
            }
            for row in rows {
                let id = required_id(&row["ShareID"])?;
                if !seen.insert(id.clone()) {
                    return Err(invalid_page());
                }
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
        }
        Err(invalid_page())
    }

    async fn upload_module(
        &self,
        artifact: &Artifact,
        digest: &crate::ArtifactDigest,
    ) -> Result<String, PublishError> {
        let metadata = json!({"upload_infos": [{
            "filename": artifact.name(), "file_size": digest.bytes as f64 / 1048576.0, "type": "module"
        }]}).to_string();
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
            .filter(|key| key.starts_with("wow/module/"))
            .ok_or_else(|| protocol("invalid Blackbox COS key"))?;
        if info["host"] != "wow.max-c.com" {
            return Err(protocol("invalid Blackbox public download origin"));
        }
        let object = CosObject::new(&format!("https://{bucket}.cos.{region}.myqcloud.com"), key)?;
        let raw = &info["Credentials"];
        let credentials: TemporaryCredential =
            serde_json::from_value(raw.get("Credentials").unwrap_or(raw).clone())
                .map_err(|_| protocol("invalid COS temporary credentials"))?;
        cos::put(&self.http, &object, credentials, artifact, digest).await?;
        let mut url = object.url()?;
        url.set_host(Some("wow.max-c.com"))
            .map_err(|_| protocol("invalid public object URL"))?;
        Ok(url.to_string())
    }

    async fn matches_artifact(
        &self,
        row: &Value,
        digest: &crate::ArtifactDigest,
    ) -> Result<bool, PublishError> {
        let raw = row
            .get("fileUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| protocol("Blackbox version omitted the public file URL"))?;
        let url = self.http.storage_url(raw, &["wow.max-c.com"])?;
        if url.query().is_some()
            || (!url.path().starts_with("/wow/module/")
                && !url.path().starts_with("/wow/wow_module_file/"))
        {
            return Err(protocol("unexpected Blackbox download path"));
        }
        http::matches_bytes(self.http.client.get(url), digest).await
    }
}

impl PublishPlatform for Blackbox {
    fn id(&self) -> PlatformId {
        PlatformId::Blackbox
    }

    fn binding(&self) -> &str {
        &self.binding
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
                if request.target.id.as_deref().is_some_and(|id| !positive(id)) {
                    return Err(input(
                        "Blackbox target.id must be the positive integer version ID",
                    ));
                }
                Fields::new("Blackbox module version metadata", &request.metadata)
                    .required("name", "non-blank string", non_blank)
                    .required(
                        "type",
                        "non-negative integer (1 = release, 2 = beta, 3 = alpha)",
                        integer,
                    )
                    .required(
                        "gameVersions",
                        "non-empty array of game version IDs: integers or ID strings",
                        non_empty_array(|value| identifier(value).is_some()),
                    )
                    .finish()?;
            }
            (Resource::Backup, Action::Update, None) => {
                Fields::new("Blackbox backup rename metadata", &request.metadata)
                    .required("name", "non-blank string", non_blank)
                    .finish()?;
            }
            (resource, action, artifact) => {
                return Err(input(&format!(
                    "Blackbox supports plugin upload or update with a ZIP artifact, and backup \
                     update (rename) without an artifact; got resource {resource}, action \
                     {action}, {} artifact",
                    if artifact.is_some() { "with" } else { "no" }
                )));
            }
        }
        Ok(vec![
            "authorized Heybox workshop session".into(),
            "access to selected resource and COS upload grants".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, _artifact: Option<&Artifact>) -> Option<String> {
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
        submission.claim_with_evidence(crate::journal::SubmissionEvidence::Baseline(ids))?;
        let url = self.upload_module(artifact, digest).await?;
        let versions = request.metadata["gameVersions"]
            .as_array()
            .ok_or_else(|| input("missing game versions"))?
            .iter()
            .map(required_id)
            .collect::<Result<Vec<_>, _>>()?
            .join(",");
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
        let remote_id = identifier(&result["versionId"])
            .or_else(|| identifier(&result["id"]))
            .or_else(|| request.target.id.clone())
            .ok_or_else(|| {
                PublishError::Pending("Blackbox version requires list readback".into())
            })?;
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
        if operation.target.resource == Resource::Backup {
            let Some(receipt) = receipt else {
                return Ok(Readback::Pending);
            };
            let rows = self.backups().await?;
            let matches = rows.iter().any(|row| {
                identifier(&row["ID"]).as_ref() == Some(&receipt.remote_id)
                    && row["Name"].is_string()
                    && operation.evidence.as_ref() == Some(&http::fingerprint(&row["Name"]))
            });
            return Ok(if matches {
                Readback::Verified(receipt.clone())
            } else {
                Readback::Pending
            });
        }
        let (Some(digest), Some(baseline)) = (&operation.artifact, &operation.baseline) else {
            return Ok(Readback::Pending);
        };
        let mut matched = None;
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
            if module_metadata(&row).is_some_and(|metadata| {
                operation.evidence.as_ref() == Some(&http::fingerprint(&metadata))
            }) && self.matches_artifact(&row, digest).await?
            {
                if matched.is_some() {
                    return Ok(Readback::Pending);
                }
                matched = Some(Receipt { remote_id: id });
            }
        }
        Ok(matched.map_or(Readback::Pending, Readback::Verified))
    }

    async fn check_delete(
        &self,
        operation: &Operation,
        receipt: &Receipt,
    ) -> Result<(), PublishError> {
        if operation.target.resource != Resource::Backup {
            return Err(PublishError::Capability(
                "Blackbox version public reference lookup is unavailable".into(),
            ));
        }
        let row = self
            .backups()
            .await?
            .into_iter()
            .find(|row| identifier(&row["ID"]).as_ref() == Some(&receipt.remote_id))
            .ok_or_else(|| protocol("original Blackbox backup is absent"))?;
        let branch = match (row["IsClassic"].as_bool(), identifier(&row["Strappid"])) {
            (Some(false), _) => "wowretail".into(),
            (_, Some(branch)) => branch,
            _ => return Err(protocol("Blackbox backup branch is unknown")),
        };
        self.check_backup_refs(&branch, &receipt.remote_id).await
    }

    async fn delete(&self, deletion: &Deletion<'_>) -> Result<(), PublishError> {
        let receipt = deletion.receipt();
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
                .any(|row| identifier(&row["id"]).as_ref() == Some(&receipt.remote_id))
        } else {
            self.backups()
                .await?
                .iter()
                .any(|row| identifier(&row["ID"]).as_ref() == Some(&receipt.remote_id))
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
            .map(|row| identifier(row.get("id").or_else(|| row.get("value")).unwrap_or(row)))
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
