//! Per-platform `metadata` contracts: published JSON Schemas with examples, and
//! field-level diagnostics that name every missing, invalid or unknown field.

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::platforms::{curseforge::UploadMetadata, modus::GameVersion, newbee::ReleaseOptions};
use crate::{Action, PlatformId, PublishError, Resource};

/// Blackbox module version metadata for a `plugin` upload or update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlackboxModuleMetadata {
    /// Version name shown on the module page.
    pub name: String,
    /// Blackbox module version release-channel code (common codes: 1 = release, 2 = beta, 3 = alpha; accepts any non-negative integer).
    #[serde(rename = "type")]
    pub kind: u64,
    /// Non-empty list of Heybox Workshop game version IDs from one branch (for example `23` or `"23"`; each item is a non-negative integer or a 1-128 char ASCII ID using letters, digits, `-` or `_`).
    pub game_versions: Vec<GameVersionId>,
}

/// A platform game version ID: an integer, or 1-128 letters, digits, `-` or `_`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum GameVersionId {
    Number(u64),
    Text(String),
}

/// Blackbox configuration backup rename (`backup` update, no artifact).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BlackboxBackupRename {
    /// New backup name.
    pub name: String,
}

/// ModUs add-on release (`plugin` upload or update with a ZIP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModusReleaseMetadata {
    /// Release version label.
    pub version: String,
    /// ModUs release channel type code (common codes: 1 = release, 2 = beta, 3 = alpha; accepts any non-negative integer).
    #[serde(rename = "type")]
    pub kind: u64,
    /// Release notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changelog: Option<String>,
    /// Non-empty list of supported `{gameVersion, server}` pairs (common `server` values: `wow_retail`, `wow_classic`, `wow_classic_era`, `wow_classic_cata`, `wow_classic_titan`, `wow_anniversary`, `wow_forever`).
    pub supported_game_versions_reqs: Vec<GameVersion>,
}

/// ModUs project fields (`project` create or update, no artifact). Values are
/// forwarded to ModUs unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModusProjectMetadata {
    /// Project name; required when creating a project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_name: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_dependencies: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synchronization_type: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_tier_id: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images_ops: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_base64s_reqs: Option<Value>,
}

/// Every key ModUs project metadata accepts.
pub(crate) const MODUS_PROJECT_FIELDS: &[&str] = &[
    "name",
    "altName",
    "summary",
    "repoUrl",
    "description",
    "categories",
    "requiredDependencies",
    "synchronizationType",
    "license",
    "requiredTierId",
    "images",
    "imagesOps",
    "screenshotBase64sReqs",
];

/// ModUs configuration backup rename (`backup` update, no artifact).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModusBackupRename {
    /// New backup name.
    pub backup_name: String,
}

/// DD add-on or WeakAura metadata. Other fields are forwarded to DD unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DdResourceMetadata {
    /// Resource name.
    pub name: String,
    /// Release version; alternatively `latest_version.version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<DdLatestVersion>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// DD nested release version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DdLatestVersion {
    pub version: String,
}

/// The `metadata` contract for one platform, resource and action set.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct MetadataSchema {
    pub platform: PlatformId,
    pub resource: Resource,
    pub actions: Vec<Action>,
    /// The `artifact` the operation expects.
    pub artifact: String,
    /// JSON Schema for `metadata`, with `description` and `examples`.
    pub schema: Value,
}

struct Variant {
    platform: PlatformId,
    resource: Resource,
    actions: &'static [Action],
    artifact: &'static str,
    description: &'static str,
    schema: fn() -> Value,
    example: fn() -> Value,
}

const NON_BLANK: &str = r"\S";

const VARIANTS: &[Variant] = &[
    Variant {
        platform: PlatformId::Curseforge,
        resource: Resource::Plugin,
        actions: &[Action::Upload],
        artifact: "ZIP archive",
        description: "CurseForge upload metadata (official Upload API field names). \
            Requires changelog and releaseType, plus gameVersions or gameVersionNames \
            unless parentFileID is set.",
        schema: || {
            let mut schema = inline::<UploadMetadata>();
            refine(&mut schema, "changelog", json!({"maxLength": 1 << 20}));
            refine(
                &mut schema,
                "releaseType",
                json!({"enum": ["alpha", "beta", "release"]}),
            );
            refine(
                &mut schema,
                "changelogType",
                json!({"enum": ["text", "html", "markdown", null]}),
            );
            refine(&mut schema, "displayName", json!({"pattern": NON_BLANK}));
            refine(
                &mut schema,
                "gameVersions",
                json!({"minItems": 1, "items": {"type": "integer", "minimum": 1}}),
            );
            refine(
                &mut schema,
                "gameVersionNames",
                json!({"minItems": 1, "items": {"type": "string", "pattern": NON_BLANK}}),
            );
            refine(&mut schema, "parentFileID", json!({"minimum": 1}));
            schema["anyOf"] = json!([
                {
                    "required": ["gameVersions"],
                    "not": {"required": ["parentFileID"]}
                },
                {
                    "required": ["gameVersionNames"],
                    "not": {"required": ["parentFileID"]}
                },
                {
                    "required": ["parentFileID"],
                    "not": {
                        "anyOf": [
                            {"required": ["gameVersions"]},
                            {"required": ["gameVersionNames"]}
                        ]
                    }
                }
            ]);
            schema
        },
        example: || {
            json!({"changelog": "Fixed tooltip errors.", "changelogType": "markdown",
                "releaseType": "release", "gameVersions": [12345]})
        },
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::Plugin,
        actions: &[Action::Upload, Action::Update],
        artifact: "ZIP archive",
        description: "Blackbox module version metadata. Update also requires target.id \
            (the existing version ID).",
        schema: || {
            let mut schema = inline::<BlackboxModuleMetadata>();
            refine(&mut schema, "name", json!({"pattern": NON_BLANK}));
            refine(
                &mut schema,
                "gameVersions",
                json!({
                    "minItems": 1,
                    "items": {
                        "anyOf": [
                            {"type": "integer", "minimum": 0},
                            {"type": "string", "minLength": 1, "maxLength": 128, "pattern": "^[A-Za-z0-9_-]+$"}
                        ]
                    }
                }),
            );
            schema
        },
        example: || json!({"name": "1.2.0", "type": 1, "gameVersions": [23]}),
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::Backup,
        actions: &[Action::Update],
        artifact: "none",
        description: "Blackbox backup rename. target.id is the backup ID.",
        schema: || {
            let mut schema = inline::<BlackboxBackupRename>();
            refine(&mut schema, "name", json!({"pattern": NON_BLANK}));
            schema
        },
        example: || json!({"name": "Main UI"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Plugin,
        actions: &[Action::Upload, Action::Update],
        artifact: "ZIP archive with a .toc file",
        description: "ModUs add-on release metadata. target.project is a ModUs project ID \
            of at least 200000000; update also requires target.id (the file ID).",
        schema: || {
            let mut schema = inline::<ModusReleaseMetadata>();
            refine(&mut schema, "version", json!({"pattern": NON_BLANK}));
            refine(
                &mut schema,
                "supportedGameVersionsReqs",
                json!({"minItems": 1}),
            );
            if let Some(items) =
                schema["properties"]["supportedGameVersionsReqs"]["items"].as_object_mut()
                && let Some(properties) = items.get_mut("properties").and_then(Value::as_object_mut)
            {
                for field in ["gameVersion", "server"] {
                    if let Some(property) = properties.get_mut(field).and_then(Value::as_object_mut)
                    {
                        property.insert("minLength".into(), json!(1));
                    }
                }
            }
            schema
        },
        example: || {
            json!({"version": "1.2.0", "type": 1, "changelog": "Fixed tooltip errors.",
                "supportedGameVersionsReqs": [{"gameVersion": "12.0.5", "server": "wow_retail"}]})
        },
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Project,
        actions: &[Action::Create],
        artifact: "none",
        description: "ModUs project creation. name is required; other listed fields are \
            forwarded unchanged.",
        schema: || {
            let mut schema = inline::<ModusProjectMetadata>();
            schema["required"] = json!(["name"]);
            refine(
                &mut schema,
                "name",
                json!({"type": "string", "pattern": NON_BLANK}),
            );
            schema
        },
        example: || json!({"name": "My Addon", "summary": "Short description"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Project,
        actions: &[Action::Update],
        artifact: "none",
        description: "ModUs project update. Set at least one listed field; target.id is \
            the project ID.",
        schema: || {
            let mut schema = inline::<ModusProjectMetadata>();
            schema["minProperties"] = json!(1);
            schema
        },
        example: || json!({"summary": "Short description"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Backup,
        actions: &[Action::Update],
        artifact: "none",
        description: "ModUs backup rename. target.project is the build number (0-4) and \
            target.id the backup ID.",
        schema: || {
            let mut schema = inline::<ModusBackupRename>();
            refine(&mut schema, "backupName", json!({"pattern": NON_BLANK}));
            schema
        },
        example: || json!({"backupName": "Main UI"}),
    },
    Variant {
        platform: PlatformId::Newbee,
        resource: Resource::Plugin,
        actions: &[Action::Upload],
        artifact: "add-on project directory containing ncc.json",
        description: "NewBee add-on release options passed to the official ncc CLI. \
            Values must not start with '-' or '@'.",
        schema: inline::<ReleaseOptions>,
        example: || json!({"version": "1.2.0", "changelog": "Fixed tooltip errors."}),
    },
    Variant {
        platform: PlatformId::Newbee,
        resource: Resource::WeakAura,
        actions: &[Action::Upload],
        artifact: "WeakAura import text file (!WA:...)",
        description: "NewBee WeakAura release options. changelog is required and \
            game_versions is not accepted.",
        schema: || {
            let mut schema = inline::<ReleaseOptions>();
            schema["required"] = json!(["version", "changelog"]);
            if let Some(properties) = schema["properties"].as_object_mut() {
                properties.remove("game_versions");
            }
            refine(
                &mut schema,
                "changelog",
                json!({"type": "string", "minLength": 1}),
            );
            schema
        },
        example: || json!({"version": "1.2.0", "changelog": "Fixed tooltip errors."}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::Plugin,
        actions: &[Action::Upload, Action::Create, Action::Update],
        artifact: "ZIP archive",
        description: "DD add-on metadata. Do not set sn; update uses target.id.",
        schema: dd_resource_schema,
        example: || json!({"name": "My Addon", "version": "1.2.0"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::WeakAura,
        actions: &[Action::Upload, Action::Create, Action::Update],
        artifact: "WeakAura import text file (!WA:...)",
        description: "DD WeakAura metadata. Do not set sn; update uses target.id.",
        schema: dd_resource_schema,
        example: || json!({"name": "My Aura", "version": "1.2.0"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::Backup,
        actions: &[Action::Upload],
        artifact: "backup ZIP with manifest.json",
        description: "DD backup upload. metadata is ignored; manifest.json inside the ZIP \
            supplies the name and game type.",
        schema: || json!({"type": "object"}),
        example: || json!({}),
    },
];

fn dd_resource_schema() -> Value {
    let mut schema = inline::<DdResourceMetadata>();
    refine(&mut schema, "name", json!({"pattern": NON_BLANK}));
    schema["anyOf"] = json!([{"required": ["version"]}, {"required": ["latest_version"]}]);
    schema["not"] = json!({"required": ["sn"]});
    schema
}

/// Inline JSON Schema for `T`, without a root `$schema` or `$defs`.
fn inline<T: JsonSchema>() -> Value {
    let generator = SchemaSettings::draft2020_12()
        .with(|settings| settings.inline_subschemas = true)
        .into_generator();
    let mut value = generator.into_root_schema_for::<T>().to_value();
    if let Some(object) = value.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
    }
    value
}

fn refine(schema: &mut Value, field: &str, extra: Value) {
    if let (Some(property), Value::Object(extra)) =
        (schema["properties"][field].as_object_mut(), extra)
    {
        property.extend(extra);
    }
}

impl Variant {
    fn schema(&self) -> Value {
        let mut schema = (self.schema)();
        schema["description"] = json!(self.description);
        schema["examples"] = json!([(self.example)()]);
        schema
    }
}

/// Every platform's `metadata` contract, keyed by platform, resource and action.
pub fn platform_metadata_schemas() -> Vec<MetadataSchema> {
    VARIANTS
        .iter()
        .map(|variant| MetadataSchema {
            platform: variant.platform,
            resource: variant.resource,
            actions: variant.actions.to_vec(),
            artifact: variant.artifact.into(),
            schema: variant.schema(),
        })
        .collect()
}

/// Adds one `if`/`then` rule per variant so the request schema states the
/// exact `metadata` each platform, resource and action accepts.
pub(crate) fn request_schema(schema: &mut Schema) {
    let rules = VARIANTS
        .iter()
        .map(|variant| {
            json!({
                "if": {
                    "properties": {
                        "platform": {"const": variant.platform},
                        "action": {"enum": variant.actions},
                        "target": {
                            "properties": {"resource": {"const": variant.resource}},
                            "required": ["resource"]
                        }
                    },
                    "required": ["platform", "action", "target"]
                },
                "then": {"properties": {"metadata": variant.schema()}}
            })
        })
        .collect();
    schema.insert("allOf".into(), Value::Array(rules));
}

/// Collects every metadata problem, then reports them in one message.
pub(crate) struct Fields<'a> {
    subject: &'static str,
    object: Option<&'a Map<String, Value>>,
    requires: Vec<String>,
    known: Vec<&'static str>,
    missing: Vec<&'static str>,
    invalid: Vec<String>,
    problems: Vec<String>,
    deny_unknown: bool,
}

impl<'a> Fields<'a> {
    pub(crate) fn new(subject: &'static str, metadata: &'a Value) -> Self {
        let object = metadata.as_object();
        Self {
            subject,
            object,
            requires: Vec::new(),
            known: Vec::new(),
            missing: Vec::new(),
            invalid: Vec::new(),
            problems: if object.is_some() {
                Vec::new()
            } else {
                vec!["metadata must be a JSON object".into()]
            },
            deny_unknown: false,
        }
    }

    /// A present, non-null value.
    pub(crate) fn get(&self, name: &str) -> Option<&'a Value> {
        self.object?.get(name).filter(|value| !value.is_null())
    }

    pub(crate) fn present(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub(crate) fn required(
        self,
        name: &'static str,
        expected: &str,
        valid: impl Fn(&Value) -> bool,
    ) -> Self {
        let value = self.get(name);
        self.field(name, value, Some(expected), expected, valid)
    }

    pub(crate) fn optional(
        self,
        name: &'static str,
        expected: &str,
        valid: impl Fn(&Value) -> bool,
    ) -> Self {
        let value = self.get(name);
        self.field(name, value, None, expected, valid)
    }

    /// Check `value` under `name`, a required field when `requires` is set.
    pub(crate) fn field(
        mut self,
        name: &'static str,
        value: Option<&Value>,
        requires: Option<&str>,
        expected: &str,
        valid: impl Fn(&Value) -> bool,
    ) -> Self {
        self.known.push(name);
        if let Some(requires) = requires {
            self.requires.push(format!("{name} ({requires})"));
        }
        match value {
            Some(value) if !valid(value) => {
                self.invalid.push(format!("{name} (expected {expected})"))
            }
            None if requires.is_some() => self.missing.push(name),
            _ => {}
        }
        self
    }

    /// Accept these fields with any value.
    pub(crate) fn allow(mut self, names: &[&'static str]) -> Self {
        self.known.extend_from_slice(names);
        self
    }

    /// A requirement that spans fields, listed after the required fields.
    pub(crate) fn requires(mut self, text: &str) -> Self {
        self.requires.push(text.into());
        self
    }

    pub(crate) fn rule(mut self, ok: bool, problem: &str) -> Self {
        if !ok {
            self.problems.push(problem.into());
        }
        self
    }

    pub(crate) fn deny_unknown(mut self) -> Self {
        self.deny_unknown = true;
        self
    }

    pub(crate) fn finish(self) -> Result<(), PublishError> {
        let unknown: Vec<&str> = if self.deny_unknown {
            self.object
                .into_iter()
                .flat_map(|fields| fields.keys())
                .map(String::as_str)
                .filter(|key| !self.known.contains(key))
                .collect()
        } else {
            Vec::new()
        };
        if self.missing.is_empty()
            && self.invalid.is_empty()
            && unknown.is_empty()
            && self.problems.is_empty()
        {
            return Ok(());
        }
        let mut parts = vec![if self.requires.is_empty() {
            format!("{} is invalid", self.subject)
        } else {
            format!("{} requires {}", self.subject, list(&self.requires))
        }];
        if !self.missing.is_empty() {
            parts.push(format!("missing: {}", self.missing.join(", ")));
        }
        if !self.invalid.is_empty() {
            parts.push(format!("invalid: {}", self.invalid.join(", ")));
        }
        if !unknown.is_empty() {
            parts.push(format!(
                "unknown fields: {} (allowed: {})",
                unknown.join(", "),
                self.known.join(", ")
            ));
        }
        parts.extend(self.problems);
        Err(PublishError::Input(parts.join("; ")))
    }
}

fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [init @ .., last] => format!("{}, and {last}", init.join(", ")),
    }
}

/// A non-blank string.
pub(crate) fn non_blank(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

/// A non-negative integer.
pub(crate) fn integer(value: &Value) -> bool {
    value.as_u64().is_some()
}

/// A positive integer.
pub(crate) fn positive_integer(value: &Value) -> bool {
    value.as_u64().is_some_and(|number| number > 0)
}

/// A string equal to one of `options`.
pub(crate) fn one_of(options: &'static [&'static str]) -> impl Fn(&Value) -> bool {
    move |value| value.as_str().is_some_and(|text| options.contains(&text))
}

/// A non-empty array whose items all satisfy `item`.
pub(crate) fn non_empty_array(item: impl Fn(&Value) -> bool) -> impl Fn(&Value) -> bool {
    move |value| {
        value
            .as_array()
            .is_some_and(|items| !items.is_empty() && items.iter().all(&item))
    }
}
