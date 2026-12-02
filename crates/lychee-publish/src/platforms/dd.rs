//! NetEase DD publishing through an explicitly supplied author signer.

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
use super::http::{
    self, Http, PageCoverage, identifier, input, number, positive, protocol, required_id,
};
use crate::journal::SubmissionEvidence;
use crate::metadata::{Fields, non_blank};
use crate::platform::BackupComponentDigest;
use crate::{
    Action, Artifact, Deletion, Operation, PlatformId, PublishError, PublishPlatform,
    PublishRequest, Readback, Receipt, Resource, Submission,
};

const ORIGIN: &str = "https://uiapi.w.163.com";
const BACKUP_GROUPS: [&str; 5] = ["known_addon", "unknown_addon", "wtf", "material", "font"];
const STORAGE_HOSTS: &[&str] = &[".126.net", ".127.net", ".163.com", ".netease.com"];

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
        let mut url = self.http.route(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let raw = body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|_| input("invalid DD body"))?;
        let signed = self.signer.sign(&url, raw.as_deref())?;
        let endpoint = Url::parse(&signed.url).map_err(|_| protocol("invalid DD signed URL"))?;
        if !http::clean_url(&endpoint)
            || endpoint.origin() != url.origin()
            || endpoint.path() != url.path()
            || !same_query(&url, &endpoint)
        {
            return Err(protocol(
                "DD signer changed the original endpoint or arguments",
            ));
        }
        let method = if raw.is_some() {
            Method::POST
        } else {
            Method::GET
        };
        let mut request = self.http.client.request(method, endpoint);
        for (name, value) in signed.headers {
            let name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| protocol("invalid DD signed header"))?;
            if name != "cookie" && name != "authorization" && !name.as_str().starts_with("x-") {
                return Err(protocol("unexpected DD signed header"));
            }
            let mut value =
                HeaderValue::from_str(&value).map_err(|_| protocol("invalid DD signed header"))?;
            value.set_sensitive(true);
            request = request.header(name, value);
        }
        if let Some(raw) = raw {
            request = request
                .header("Content-Type", "application/json;charset=UTF-8")
                .body(raw);
        }
        let reply = http::json(request).await?;
        match number(&reply["code"]) {
            Some(200) if reply.get("result").is_some() => Ok(reply),
            Some(200) | None => Err(protocol("DD response omitted status or result")),
            Some(408 | 409 | 425 | 429 | 500..=599) => {
                Err(PublishError::Pending("DD outcome awaits readback".into()))
            }
            Some(_) => Err(PublishError::Rejected("DD rejected the request".into())),
        }
    }

    async fn plugin_grant(&self, artifact: &Artifact) -> Result<(Url, Url), PublishError> {
        let value = self
            .call(
                "/file/upload",
                &[
                    ("file_type", "a19-ui-res"),
                    ("business_id", "addon"),
                    ("mime_type", "application/zip"),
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
        self.http.storage_url(
            raw.as_str()
                .ok_or_else(|| protocol("DD storage URL is missing"))?,
            STORAGE_HOSTS,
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
        for row in items(&games["result"])? {
            let game = game_type(row).ok_or_else(|| protocol("DD game type is missing"))?;
            game_types.insert(game);
        }
        if game_types.is_empty() {
            return Err(protocol("DD returned no game types"));
        }
        game_types.extend(backups.iter().filter_map(game_type));

        for game in game_types {
            let mut coverage = PageCoverage::default();
            let mut complete = false;
            let game = game.to_string();
            for page in 1..=1000 {
                let page = page.to_string();
                let reply = self
                    .call(
                        "/share/list",
                        &[
                            ("game_type", &game),
                            ("origin", "created"),
                            ("page", &page),
                            ("size", "100"),
                            ("search_text", ""),
                            ("sort_type", "mtime"),
                        ],
                        None,
                    )
                    .await?;
                let rows = items(&reply["result"])?;
                complete = coverage.include(
                    &json!(total(&reply)?),
                    rows.len(),
                    100,
                    rows.iter().map(resource_id),
                )?;
                for row in rows {
                    let backup = if let Some(backup) = identifier(&row["backup_sn"]) {
                        backup
                    } else {
                        let share = resource_id(row)?;
                        let detail = self.call("/share/detail", &[("sn", &share)], None).await?;
                        let detail = &detail["result"];
                        if resource_id(detail)? != share {
                            return Err(protocol("DD share detail identity changed"));
                        }
                        required_id(&detail["backup_sn"])?
                    };
                    if backup == remote_id {
                        return Err(PublishError::Rejected(
                            "DD backup has a public share".into(),
                        ));
                    }
                }
                if complete {
                    break;
                }
            }
            if !complete {
                return Err(protocol("DD reference pagination exceeded its limit"));
            }
        }
        Ok(())
    }

    async fn submit_backup(
        &self,
        submission: &Submission<'_>,
        archive: &Artifact,
    ) -> Result<Receipt, PublishError> {
        let backup = backup_bundle(archive)?;
        submission.claim_with_evidence(SubmissionEvidence::BackupComponents(backup.components))?;
        let reply = self
            .call("/backup/pre_create", &[], Some(&backup.manifest))
            .await?;
        let grant = &reply["result"];
        let receipt = Receipt {
            remote_id: resource_id(grant)?,
        };
        submission.remember(&receipt)?;
        for (group, bytes) in backup.groups {
            let entry = grant
                .get(group)
                .filter(|entry| entry.is_object())
                .ok_or_else(|| protocol("DD backup grant omitted an archive component"))?;
            match entry.get("u_url") {
                None | Some(Value::Null) => {}
                Some(Value::String(value)) if value.is_empty() => {}
                Some(raw) => {
                    let url = self.storage(raw)?;
                    http::send(
                        self.http
                            .client
                            .put(url)
                            .header("Content-Type", "application/zip")
                            .body(bytes),
                    )
                    .await?;
                }
            }
        }
        submission.mark_finalizing()?;
        self.call(
            "/backup/finish_create",
            &[],
            Some(&json!({"sn": receipt.remote_id})),
        )
        .await?;
        if let Some(name) = backup.manifest["name"].as_str() {
            self.call(
                "/backup/modify_name",
                &[],
                Some(&json!({"sn": receipt.remote_id, "name": name})),
            )
            .await?;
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
        let artifact = artifact.ok_or_else(|| input("DD publishing requires a local artifact"))?;
        if request.target.resource == Resource::Backup {
            if request.action != Action::Upload || request.target.id.is_some() {
                return Err(input("DD backup publishing requires a new backup upload"));
            }
            let bundle = backup_bundle(artifact)?;
            if game_type(&bundle.manifest)
                .is_none_or(|game| game.to_string() != request.target.project)
            {
                return Err(input("DD backup manifest differs from selected game type"));
            }
        } else {
            let subject = match request.target.resource {
                Resource::Plugin => {
                    archive::check(artifact)?;
                    "DD add-on metadata"
                }
                Resource::WeakAura => {
                    wa_code(artifact)?;
                    "DD WeakAura metadata"
                }
                _ => {
                    return Err(input(
                        "DD supports target.resource plugin, weak_aura or backup",
                    ));
                }
            };
            if request.action == Action::Update && request.target.id.is_none() {
                return Err(input(
                    "DD update requires target.id (the existing resource sn)",
                ));
            }
            if request.action != Action::Update && request.target.id.is_some() {
                return Err(input(
                    "DD target.id is only valid with action update; omit it to create a resource",
                ));
            }
            let fields = Fields::new(subject, &request.metadata).required(
                "name",
                "non-blank string",
                non_blank,
            );
            // DD reads `latest_version.version` in preference to `version`.
            let nested = request.metadata["latest_version"].get("version");
            let fields = match nested {
                Some(version) => fields.field(
                    "latest_version.version",
                    Some(version),
                    Some("non-blank string"),
                    "non-blank string",
                    non_blank,
                ),
                None => fields.required(
                    "version",
                    "non-blank string, or latest_version.version",
                    non_blank,
                ),
            };
            fields
                .rule(
                    request.metadata.get("sn").is_none(),
                    "sn must not be set in metadata; use target.id with action update",
                )
                .finish()?;
        }
        Ok(vec![
            "DD author authorization and request signer".into(),
            "access to the original game and resource".into(),
        ])
    }

    fn evidence(&self, request: &PublishRequest, artifact: Option<&Artifact>) -> Option<String> {
        if request.target.resource == Resource::Backup {
            let backup = backup_bundle(artifact?).ok()?;
            return backup_projection(&backup.manifest).map(|value| http::fingerprint(&value));
        }
        metadata_projection(&request.metadata).map(|value| http::fingerprint(&value))
    }

    async fn submit(
        &self,
        submission: &Submission<'_>,
        request: &PublishRequest,
        artifact: Option<&Artifact>,
    ) -> Result<Receipt, PublishError> {
        let artifact = artifact.ok_or_else(|| input("missing DD artifact"))?;
        if request.target.resource == Resource::Backup {
            return self.submit_backup(submission, artifact).await;
        }
        let mut body = request.metadata.clone();
        body["game_type"] = json!(
            request
                .target
                .project
                .parse::<u64>()
                .map_err(|_| input("invalid DD game type"))?
        );
        let update = request.action == Action::Update;
        let grant = if request.target.resource == Resource::Plugin {
            Some(self.plugin_grant(artifact).await?)
        } else {
            body["content"] = json!(wa_code(artifact)?);
            None
        };
        submission.claim()?;
        if let Some(id) = &request.target.id {
            body["sn"] = json!(id);
            submission.remember(&Receipt {
                remote_id: id.clone(),
            })?;
        }
        let resource = if let Some((upload, download)) = grant {
            http::send(
                self.http
                    .client
                    .put(upload)
                    .header("Content-Type", "application/zip")
                    .body(artifact.bytes().to_vec()),
            )
            .await?;
            body["detail_url"] = json!(download.to_string());
            "addon"
        } else {
            "wa"
        };
        let verb = if update { "modify" } else { "create" };
        let reply = self
            .call(&format!("/{resource}/{verb}"), &[], Some(&body))
            .await?;
        let result = &reply["result"];
        let returned = resource_id(result).ok();
        if request
            .target
            .id
            .as_ref()
            .zip(returned.as_ref())
            .is_some_and(|(expected, actual)| expected != actual)
        {
            return Err(protocol("DD returned a different target identity"));
        }
        let remote_id = returned
            .or_else(|| request.target.id.clone())
            .ok_or_else(|| protocol("DD response omitted the committed resource ID"))?;
        Ok(Receipt { remote_id })
    }

    async fn readback(
        &self,
        operation: &Operation,
        receipt: Option<&Receipt>,
    ) -> Result<Readback, PublishError> {
        let Some(receipt) = receipt else {
            return Ok(Readback::Pending);
        };
        let path = match operation.target.resource {
            Resource::Plugin => "/addon/detail_v2",
            Resource::WeakAura => "/wa/detail",
            Resource::Backup => "/backup/detail",
            Resource::Project => return Ok(Readback::Pending),
        };
        let reply = self.call(path, &[("sn", &receipt.remote_id)], None).await?;
        let raw = &reply["result"];
        let value = if let Some(items) = raw.as_array().filter(|items| items.len() == 1) {
            &items[0]
        } else {
            raw
        };
        if resource_id(value)? != receipt.remote_id
            || game_type(value).is_none_or(|game| game.to_string() != operation.target.project)
        {
            return Ok(Readback::Pending);
        }
        let Some(digest) = &operation.artifact else {
            return Ok(Readback::Pending);
        };
        let matches = match operation.target.resource {
            Resource::Plugin => {
                let file = value["latest_version"]
                    .get("file_path")
                    .unwrap_or(&value["detail_url"]);
                let url = self.storage(file)?;
                if url.query().is_some() {
                    return Err(protocol("DD readback requires a stable archive URL"));
                }
                http::matches_bytes(self.http.client.get(url), digest).await?
            }
            Resource::WeakAura => value["content"].as_str().is_some_and(|code| {
                blake3::hash(code.as_bytes()).to_hex().as_str() == digest.blake3
            }),
            Resource::Backup => {
                // An allocated backup ID can exist before its components have been committed.
                operation.finalizing
                    && backup_components_match(value, operation.backup_components.as_ref())
                    && self
                        .backup_rows()
                        .await?
                        .iter()
                        .any(|row| identifier(&row["sn"]).as_ref() == Some(&receipt.remote_id))
            }
            Resource::Project => false,
        };
        let metadata_matches = operation.evidence.as_ref().is_none_or(|evidence| {
            let projection = if operation.target.resource == Resource::Backup {
                backup_projection(value)
            } else {
                metadata_projection(value)
            };
            projection.is_some_and(|meta| &http::fingerprint(&meta) == evidence)
        });
        Ok(if matches && metadata_matches {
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
                "DD public reference lookup is unavailable for this resource".into(),
            ));
        }
        let backups = self.backup_rows().await?;
        if !backups
            .iter()
            .any(|row| identifier(&row["sn"]).as_ref() == Some(&receipt.remote_id))
        {
            return Err(protocol("DD backup is absent from the complete owned list"));
        }
        self.backup_references(&receipt.remote_id, &backups).await
    }

    async fn delete(&self, deletion: &Deletion<'_>) -> Result<(), PublishError> {
        let receipt = deletion.receipt();
        self.call(
            "/backup/delete",
            &[],
            Some(&json!({"sn": receipt.remote_id})),
        )
        .await?;
        Ok(())
    }

    async fn readback_delete(
        &self,
        _operation: &Operation,
        receipt: &Receipt,
    ) -> Result<Readback, PublishError> {
        let present = self
            .backup_rows()
            .await?
            .iter()
            .any(|row| identifier(&row["sn"]).as_ref() == Some(&receipt.remote_id));
        Ok(if present {
            Readback::Pending
        } else {
            Readback::Deleted
        })
    }
}

fn wa_code(artifact: &Artifact) -> Result<&str, PublishError> {
    std::str::from_utf8(artifact.bytes())
        .ok()
        .filter(|text| text.starts_with("!WA:") && !text.contains('\0'))
        .ok_or_else(|| input("expected UTF-8 WeakAura import text"))
}

fn resource_id(value: &Value) -> Result<String, PublishError> {
    identifier(&value["sn"])
        .or_else(|| identifier(&value["share_sn"]))
        .or_else(|| identifier(&value["backup_sn"]))
        .or_else(|| identifier(value))
        .ok_or_else(|| protocol("DD result omitted its resource identity"))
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
        let entries = value[group][key].as_array()?;
        groups.insert(group.into(), json!(entries));
    }
    let name = value["name"].as_str()?;
    Some(json!({"groups": groups, "name": name}))
}
