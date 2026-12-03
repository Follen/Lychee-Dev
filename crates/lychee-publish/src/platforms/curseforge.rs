//! Official CurseForge upload and Core API readback.

use std::time::Duration;

use reqwest::multipart::{Form, Part};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::http::{
    Credential, Http, PageCoverage, identifier, input, json, number, positive, protocol,
    required_id, secret,
};
use super::{archive, http};
use crate::metadata::{Fields, non_blank, non_empty_array, one_of, positive_integer};
use crate::{
    Action, Artifact, Operation, PlatformId, PublishError, PublishPlatform, PublishRequest,
    Readback, Receipt, Resource, Submission,
};

const CORE: &str = "https://api.curseforge.com";
const UPLOAD: &str = "https://wow.curseforge.com";
const MAX_FILE_INDEX_PLUS_SIZE: usize = 10_000;
const MAX_PAGE_SIZE: usize = 50;
const RELATION_TYPES: &[&str] = &[
    "embeddedLibrary",
    "incompatible",
    "optionalDependency",
    "requiredDependency",
    "tool",
];
const RELATIONS: &str = "{\"projects\": [{\"slug\": non-blank string, \"type\": \
    embeddedLibrary|incompatible|optionalDependency|requiredDependency|tool, \
    \"projectID\"?: positive integer}]}";

fn relations_valid(value: &Value) -> bool {
    let Some(relations) = value.as_object() else {
        return false;
    };
    relations.keys().all(|key| key == "projects")
        && relations
            .get("projects")
            .and_then(Value::as_array)
            .is_some_and(|projects| {
                projects.iter().all(|relation| {
                    relation.as_object().is_some_and(|fields| {
                        fields
                            .keys()
                            .all(|key| matches!(key.as_str(), "slug" | "type" | "projectID"))
                            && fields.get("slug").is_some_and(non_blank)
                            && fields.get("type").is_some_and(one_of(RELATION_TYPES))
                            && fields
                                .get("projectID")
                                .is_none_or(|id| id.is_null() || positive_integer(id))
                    })
                })
            })
}

/// Official Upload API metadata, using the platform's wire field names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UploadMetadata {
    /// Release notes text (up to 1 MiB).
    pub changelog: String,
    /// Markup format for `changelog`: `text`, `html`, or `markdown`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changelog_type: Option<String>,
    /// Optional human-readable file display name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Release channel: `alpha`, `beta`, or `release`.
    pub release_type: String,
    /// CurseForge numeric game version IDs; mutually exclusive with `parentFileID`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_versions: Option<Vec<u64>>,
    /// CurseForge game version names (for example `"12.0.5"`); mutually exclusive with `parentFileID`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_version_names: Option<Vec<String>>,
    /// Existing parent file ID for an additional file; mutually exclusive with `gameVersions` and `gameVersionNames`.
    #[serde(rename = "parentFileID", skip_serializing_if = "Option::is_none")]
    pub parent_file_id: Option<u64>,
    /// When `true`, hold the file for manual release on CurseForge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_marked_for_manual_release: Option<bool>,
    /// Optional dependency declarations (`embeddedLibrary`, `incompatible`, `optionalDependency`, `requiredDependency`, `tool`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relations: Option<Relations>,
}

/// Optional dependency declarations for a CurseForge release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Relations {
    pub projects: Vec<Relation>,
}

/// Dependency relation in official upload metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Relation {
    pub slug: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "projectID", skip_serializing_if = "Option::is_none")]
    pub project_id: Option<u64>,
}

/// CurseForge API adapter. Credential providers are invoked only at runtime.
pub struct CurseForge {
    core: Http,
    upload: Http,
    key: Credential,
    token: Credential,
    binding: String,
    upload_timeout: Duration,
}

impl CurseForge {
    /// Use the official endpoints with an explicitly selected account.
    ///
    /// # Errors
    ///
    /// Returns an error for an invalid account identity or HTTP configuration.
    pub fn new(
        account: &str,
        key: impl Fn() -> Result<String, PublishError> + Send + Sync + 'static,
        token: impl Fn() -> Result<String, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        Self::with_endpoints(account, CORE, UPLOAD, key, token)
    }

    /// Configure the official endpoints or literal loopback fixture endpoints.
    ///
    /// # Errors
    ///
    /// Returns an error when the endpoints or account are outside the supported scope.
    pub fn with_endpoints(
        account: &str,
        core: &str,
        upload: &str,
        key: impl Fn() -> Result<String, PublishError> + Send + Sync + 'static,
        token: impl Fn() -> Result<String, PublishError> + Send + Sync + 'static,
    ) -> Result<Self, PublishError> {
        let core = Http::new(core, "api.curseforge.com")?;
        let upload = Http::new(upload, "wow.curseforge.com")?;
        if http::is_loopback(&core.origin) != http::is_loopback(&upload.origin) {
            return Err(input("CurseForge endpoints must use the same environment"));
        }
        let binding = format!("{}|{}", core.binding(account)?, upload.origin);
        Ok(Self {
            core,
            upload,
            key: Box::new(key),
            token: Box::new(token),
            binding,
            upload_timeout: Duration::from_secs(60),
        })
    }

    /// Set the deadline for the single upload request.
    pub fn with_upload_timeout(mut self, timeout: Duration) -> Self {
        self.upload_timeout = timeout;
        self
    }

    async fn files(&self, project: &str) -> Result<Vec<Value>, PublishError> {
        let mut files = Vec::new();
        let mut coverage = PageCoverage::default();
        while files.len() < MAX_FILE_INDEX_PLUS_SIZE {
            let endpoint = self.core.route(&format!("/v1/mods/{project}/files"));
            let offset = files.len();
            let page_size = MAX_PAGE_SIZE.min(MAX_FILE_INDEX_PLUS_SIZE - offset);
            let value = json(
                self.core
                    .client
                    .get(endpoint)
                    .header("x-api-key", secret(&self.key)?)
                    .query(&[("index", offset), ("pageSize", page_size)]),
            )
            .await?;
            let rows = value["data"]
                .as_array()
                .ok_or_else(|| protocol("CurseForge file list is missing"))?;
            let pagination = &value["pagination"];
            if number(&pagination["totalCount"])
                .is_some_and(|n| n > MAX_FILE_INDEX_PLUS_SIZE as u64)
            {
                return Err(PublishError::Capability(
                    "CurseForge file history exceeds the Core API limit of 10,000; a complete baseline is unavailable".into(),
                ));
            }
            if number(&pagination["index"]) != Some(offset as u64)
                || number(&pagination["resultCount"]) != Some(rows.len() as u64)
                || rows
                    .iter()
                    .any(|row| identifier(&row["modId"]).as_deref() != Some(project))
            {
                return Err(protocol(
                    "CurseForge file pagination changed scope or offset",
                ));
            }
            let done = coverage.include(
                &pagination["totalCount"],
                rows.len(),
                page_size,
                rows.iter().map(|row| required_id(&row["id"])),
            )?;
            files.extend(rows.iter().cloned());
            if done {
                return Ok(files);
            }
        }
        Err(protocol("CurseForge file pagination exceeded its limit"))
    }

    /// Fetch the official game-version options using the upload credential.
    ///
    /// # Errors
    ///
    /// Returns an error for missing authorization or an invalid response.
    pub async fn game_versions(&self) -> Result<Value, PublishError> {
        let value = json(
            self.upload
                .client
                .get(self.upload.route("/api/game/versions"))
                .header("X-Api-Token", secret(&self.token)?),
        )
        .await?;
        if !value.is_array() {
            return Err(protocol("CurseForge game versions are not an array"));
        }
        Ok(value)
    }
}

impl PublishPlatform for CurseForge {
    fn id(&self) -> PlatformId {
        PlatformId::Curseforge
    }

    fn binding(&self) -> &str {
        &self.binding
    }

    fn validate(
        &self,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Vec<String>, PublishError> {
        if request.action != Action::Upload || request.target.resource != Resource::Plugin {
            return Err(input(
                "CurseForge supports only action upload with target.resource plugin",
            ));
        }
        if !positive(&request.target.project) {
            return Err(input(
                "CurseForge target.project must be the positive integer project ID",
            ));
        }
        if request.target.id.is_some() {
            return Err(input("CurseForge upload must not set target.id"));
        }
        archive::check(artifact.ok_or_else(|| input("CurseForge upload requires a ZIP"))?)?;
        let fields = Fields::new("CurseForge upload metadata", &request.metadata)
            .required("changelog", "string up to 1 MiB", |value| {
                value.as_str().is_some_and(|text| text.len() <= 1 << 20)
            })
            .required(
                "releaseType",
                "alpha|beta|release",
                one_of(&["alpha", "beta", "release"]),
            )
            .optional(
                "changelogType",
                "text|html|markdown",
                one_of(&["text", "html", "markdown"]),
            )
            .optional("displayName", "non-blank string", non_blank)
            .optional(
                "gameVersions",
                "non-empty array of positive integers",
                non_empty_array(positive_integer),
            )
            .optional(
                "gameVersionNames",
                "non-empty array of non-blank strings",
                non_empty_array(non_blank),
            )
            .optional("parentFileID", "positive integer", positive_integer)
            .optional("isMarkedForManualRelease", "boolean", Value::is_boolean)
            .optional("relations", RELATIONS, relations_valid)
            .requires("gameVersions or gameVersionNames unless parentFileID is set")
            .deny_unknown();
        let parent = fields.present("parentFileID");
        let versions = fields.present("gameVersions") || fields.present("gameVersionNames");
        fields
            .rule(
                !(parent && versions),
                "parentFileID cannot be combined with gameVersions or gameVersionNames",
            )
            .rule(
                parent || versions,
                "set gameVersions (non-empty array of positive integers) or gameVersionNames \
                 (non-empty array of non-blank strings), or parentFileID for an additional file",
            )
            .finish()?;
        upload_metadata(request)?;
        Ok(vec![
            "CurseForge upload token and Core API key".into(),
            "access to the selected project and game versions".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, _: Option<&Artifact>) -> Option<String> {
        request
            .metadata
            .get("displayName")
            .filter(|v| v.is_string())
            .map(http::fingerprint)
    }

    fn preflight(&self, _request: &PublishRequest) -> Result<(), PublishError> {
        secret(&self.token)?;
        secret(&self.key)?;
        Ok(())
    }

    async fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let artifact = artifact.ok_or_else(|| input("CurseForge upload requires a ZIP"))?;
        let previous = self.files(&request.target.project).await?;
        let baseline = previous
            .iter()
            .map(|row| required_id(&row["id"]))
            .collect::<Result<Vec<_>, _>>()?;
        let metadata = serde_json::to_string(&upload_metadata(request)?)
            .map_err(|_| input("invalid CurseForge upload metadata"))?;
        let file = Part::bytes(artifact.bytes().to_vec())
            .file_name(artifact.name().to_owned())
            .mime_str("application/zip")
            .map_err(|_| protocol("cannot encode CurseForge ZIP"))?;
        let endpoint = self.upload.route(&format!(
            "/api/projects/{}/upload-file",
            request.target.project
        ));
        let upload = self
            .upload
            .client
            .post(endpoint)
            .timeout(self.upload_timeout)
            .header("X-Api-Token", secret(&self.token)?)
            .multipart(Form::new().text("metadata", metadata).part("file", file));
        submission.claim_with_evidence(crate::journal::SubmissionEvidence::Baseline(baseline))?;
        let response = json(upload).await?;
        let remote_id = required_id(&response["id"])?;
        if !positive(&remote_id) {
            return Err(protocol("invalid CurseForge file ID"));
        }
        if previous
            .iter()
            .any(|row| identifier(&row["id"]).as_ref() == Some(&remote_id))
        {
            return Err(PublishError::Pending(
                "CurseForge returned a pre-existing file ID".into(),
            ));
        }
        Ok(Receipt { remote_id })
    }

    async fn readback(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<Readback, PublishError> {
        let Some(artifact) = &operation.artifact else {
            return Ok(Readback::Pending);
        };
        let project = &operation.target.project;
        let Some(baseline) = &operation.baseline else {
            return Ok(Readback::Pending);
        };
        if let Some(receipt) = receipt {
            let id = &receipt.remote_id;
            if baseline.contains(id) {
                return Ok(Readback::Pending);
            }
            let endpoint = self.core.route(&format!("/v1/mods/{project}/files/{id}"));
            let reply = http::raw(
                self.core
                    .client
                    .get(endpoint)
                    .header("x-api-key", secret(&self.key)?),
            )
            .await?;
            if reply.status == 404 {
                return Ok(Readback::Pending);
            }
            let response = reply.success_json()?;
            let file = &response["data"];
            if identifier(&file["id"]).as_ref() != Some(id)
                || identifier(&file["modId"]).as_deref() != Some(project)
            {
                return Ok(Readback::Pending);
            }
            if rejected_file(file) {
                return Ok(Readback::Rejected);
            }
            return Ok(
                if matches_file(file, project, artifact, operation.evidence.as_deref()) {
                    Readback::Verified(receipt.clone())
                } else {
                    Readback::Pending
                },
            );
        }
        let mut found = None;
        for file in self.files(project).await? {
            let id = required_id(&file["id"])?;
            if !baseline.contains(&id)
                && matches_file(&file, project, artifact, operation.evidence.as_deref())
            {
                if found.is_some() {
                    return Ok(Readback::Pending);
                }
                found = Some(if rejected_file(&file) {
                    Readback::Rejected
                } else {
                    Readback::Verified(Receipt { remote_id: id })
                });
            }
        }
        Ok(found.unwrap_or(Readback::Pending))
    }
}

fn upload_metadata(request: &PublishRequest) -> Result<UploadMetadata, PublishError> {
    serde_json::from_value(request.metadata.clone())
        .map_err(|error| input(&format!("invalid CurseForge upload metadata: {error}")))
}

fn matches_file(
    file: &Value,
    project: &str,
    artifact: &crate::ArtifactDigest,
    display_name: Option<&str>,
) -> bool {
    identifier(&file["modId"]).as_deref() == Some(project)
        && display_name.is_none_or(|expected| http::fingerprint(&file["displayName"]) == expected)
        && number(&file["fileLength"]) == Some(artifact.bytes)
        && file["hashes"].as_array().is_some_and(|hashes| {
            hashes.iter().any(|hash| {
                number(&hash["algo"]) == Some(1)
                    && hash["value"]
                        .as_str()
                        .is_some_and(|digest| digest.eq_ignore_ascii_case(&artifact.sha1))
            })
        })
}

fn rejected_file(file: &Value) -> bool {
    // Rejected, MalwareDetected, Deleted, or FailedPublishing.
    matches!(number(&file["fileStatus"]), Some(5 | 6 | 7 | 15))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::{Response, Server, archive};
    use crate::{PlanMode, PublishEngine, Run, State};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn adapter(server: &Server) -> CurseForge {
        CurseForge::with_endpoints(
            "test",
            &server.url,
            &server.url,
            || Ok("read-key".into()),
            || Ok("upload-token".into()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn complete_baseline_fits_the_core_api_window_after_a_short_page() {
        let server = Server::start(|request, base| {
            let url = url::Url::parse(&format!("{base}{}", request.path)).unwrap();
            let params = url.query_pairs().collect::<std::collections::HashMap<_, _>>();
            let index: usize = params["index"].parse().unwrap();
            let size: usize = params["pageSize"].parse().unwrap();
            assert!((1..=50).contains(&size) && index + size <= 10_000);
            let count = if index == 0 { 1 } else { size };
            let rows: Vec<_> = (index..index + count).map(|i| json!({"id": i+1, "modId": 23})).collect();
            Response::json(200, json!({"data":rows,"pagination":{"index":index,"resultCount":count,"totalCount":10_000}}))
        }).await;
        let files = adapter(&server).files("23").await.unwrap();
        assert_eq!(files.len(), 10_000);
        assert_eq!(files.last().unwrap()["id"], 10_000);
    }

    #[tokio::test]
    async fn oversized_history_reports_the_limit_on_the_first_page() {
        let server = Server::start(|_, _| {
            Response::json(200, json!({"data":[{"id":1,"modId":23}],"pagination":{"index":0,"resultCount":1,"totalCount":10_001}}))
        }).await;
        let error = adapter(&server).files("23").await.unwrap_err();
        assert!(
            matches!(error, PublishError::Capability(ref message) if message.contains("10,000"))
        );
        assert_eq!(server.calls().len(), 1);
    }

    #[test]
    fn every_absent_upload_option_is_omitted() {
        let metadata: UploadMetadata = serde_json::from_value(json!({
            "changelog":"notes", "releaseType":"release", "parentFileID":12,
            "gameVersions":null, "gameVersionNames":null, "displayName":null,
            "changelogType":null, "isMarkedForManualRelease":null, "relations":null
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(metadata).unwrap(),
            json!({"changelog":"notes", "releaseType":"release", "parentFileID":12})
        );
    }

    #[tokio::test]
    async fn upload_omits_nulls_and_readback_handles_propagation_then_rejection() {
        for status in [7, 15] {
            let reads = AtomicUsize::new(0);
            let server = Server::start(move |request, _| {
                match (request.method.as_str(), request.path.split('?').next().unwrap()) {
                    ("POST", "/api/projects/23/upload-file") => {
                        let payload = String::from_utf8_lossy(&request.body);
                        let line = payload.lines().find(|s| s.starts_with('{')).unwrap();
                        assert_eq!(serde_json::from_str::<Value>(line).unwrap(), json!({
                            "changelog":"notes", "releaseType":"release", "gameVersions":[12],
                            "isMarkedForManualRelease":false,
                            "relations":{"projects":[{"slug":"dep", "type":"requiredDependency"}]}
                        }));
                        Response::json(200, json!({"id":81}))
                    }
                    ("GET", "/v1/mods/23/files") => Response::json(200, json!({"data":[],
                        "pagination":{"index":0,"resultCount":0,"totalCount":0}})),
                    ("GET", "/v1/mods/23/files/81") if reads.fetch_add(1, Ordering::Relaxed) < 2 =>
                        Response::bytes(404, b"not propagated".to_vec()),
                    ("GET", "/v1/mods/23/files/81") => Response::json(200,
                        json!({"data":{"id":81, "modId":23, "fileStatus":status}})),
                    _ => panic!("unexpected CurseForge request: {}", request.path),
                }
            }).await;
            let platform = adapter(&server);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("release.zip");
            std::fs::write(&path, archive()).unwrap();
            let request: PublishRequest = serde_json::from_value(json!({
                "op_id":"upload", "platform":"curseforge", "action":"upload",
                "target":{"project":"23","resource":"plugin"}, "artifact":path,
                "metadata":{"changelog":"notes", "releaseType":"release","gameVersions":[12],
                    "parentFileID":null, "displayName":null, "isMarkedForManualRelease":false,
                    "relations":{"projects":[{"slug":"dep", "type":"requiredDependency", "projectID":null}]}}
            })).unwrap();
            let engine = PublishEngine::new(&platform, &dir.path().join("journal"), &[]).unwrap();
            let Run::Execute(outcome) = engine.run(PlanMode::Execute, &request).await.unwrap()
            else {
                panic!("expected execution")
            };
            assert_eq!(
                outcome.receipt,
                Some(Receipt {
                    remote_id: "81".into()
                })
            );
            assert_eq!(
                platform
                    .readback(&outcome.operation, outcome.receipt.as_ref())
                    .await
                    .unwrap(),
                Readback::Pending
            );
            assert_eq!(
                engine.resume("upload").await.unwrap().operation.state,
                State::Rejected
            );
            assert_eq!(server.count("POST", "/api/projects/23/upload-file"), 1);
        }
    }
}
