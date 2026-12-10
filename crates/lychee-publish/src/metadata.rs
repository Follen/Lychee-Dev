//! Per-platform `metadata` contracts: published JSON Schemas with examples, and
//! field-level diagnostics that name every missing, invalid or unknown field.

use schemars::generate::SchemaSettings;
use schemars::{JsonSchema, Schema};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::platforms::{
    curseforge::UploadMetadata,
    modus::{GameVersion, ReleaseChannel},
    newbee::ReleaseOptions,
};
use crate::{Action, PlatformId, PublishError, Resource};

/// Blackbox module version metadata for a `plugin` upload or update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BlackboxModuleMetadata {
    /// Version name shown on the module page.
    pub name: String,
    /// Blackbox release channel (1 = release, 2 = beta, 3 = alpha).
    #[schemars(range(min = 1, max = 3))]
    #[serde(rename = "type")]
    pub kind: u64,
    /// Non-empty list of game version IDs from one branch. Each ID is an unsigned integer or 1–128 ASCII letters, digits, dots, underscores or hyphens. Consecutive dots are invalid.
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
    /// ModUs release channel (Release, Beta or Alpha).
    #[serde(rename = "type")]
    pub kind: ReleaseChannel,
    /// Release notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changelog: Option<String>,
    /// Non-empty list of supported `{gameVersion, server}` pairs (common `server` values: `wow_retail`, `wow_classic`, `wow_classic_era`, `wow_classic_cata`, `wow_classic_titan`, `wow_anniversary`, `wow_forever`).
    pub supported_game_versions_reqs: Vec<GameVersion>,
}

/// Inline base64 logo payload accepted by ModUs `project/release` (`screenshotBase64sReqs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModusLogoPayload {
    /// Image filename with extension (for example `"logo.png"` or `"logo.webp"`).
    pub name: String,
    /// Raw base64-encoded image bytes (without a `data:...;base64,` prefix; prefixes are stripped automatically).
    pub screenshot_base64s: String,
}

/// ModUs project category selection: comma-separated IDs (`"1000,1001"`), an array of IDs (`[1000]`), or `[{"id": 1000}]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ModusCategoryInput {
    Csv(String),
    Ids(Vec<GameVersionId>),
    Objects(Vec<ModusCategoryRef>),
}

/// Object form of a ModUs category ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModusCategoryRef {
    pub id: GameVersionId,
}

/// ModUs project license: either a JSON-encoded string (`"{\"type\":\"MIT\"}"`) or an object (`{"type":"MIT"}`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ModusLicenseInput {
    JsonString(String),
    Object(ModusLicenseObject),
}

/// Structured ModUs license object (serialized to a JSON string on the wire).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModusLicenseObject {
    /// License type such as `"MIT"`, `"GPL-3.0"`, `"All Rights Reserved"`, or `"Custom"`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Required when `type` is `"Custom"` / `"自定义"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// Gallery image mutation entry for ModUs project update (`imagesOps`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModusImageOp {
    /// Image operation: `"upload"`, `"delete"`, or `"rename"`.
    pub op: String,
    /// Target image filename for `"upload"` or `"delete"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Source filename for `"rename"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// Destination filename for `"rename"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Base64-encoded image bytes for `"upload"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
}

/// ModUs project fields (`project` create or update, no artifact).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModusProjectMetadata {
    /// Project name; required when creating a project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional alternate/localized project name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_name: Option<String>,
    /// Short one-line project summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Source repository or homepage URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    /// Full project description (Markdown/plain text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Category IDs from `lycheedev publish catalog --platform modus` (CSV string or array of IDs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<ModusCategoryInput>,
    /// Comma-separated or JSON dependency list forwarded to ModUs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_dependencies: Option<Value>,
    /// Publish platform bitmask: `1` = ModUs (default on create), `2` = BigFoot, `3` = both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 3))]
    pub synchronization_type: Option<u64>,
    /// Project license: object `{"type":"MIT"}` or JSON-encoded string `"{\"type\":\"MIT\"}"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<ModusLicenseInput>,
    /// Optional creator subscription tier ID (string or integer, or `"<null>"` on update to clear).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_tier_id: Option<GameVersionId>,
    /// Gallery image count integer (`0` for logo-only project creation; defaults to `0` automatically when `logoFile` or `screenshotBase64sReqs` is set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<u64>,
    /// Incremental gallery image mutations for project update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images_ops: Option<Vec<ModusImageOp>>,
    /// Logo payload object `{"name":"logo.png","screenshotBase64s":"<raw-base64>"}`. Prefer `logoFile` for local images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_base64s_reqs: Option<ModusLogoPayload>,
    /// Local PNG/JPEG/GIF/WebP logo file path (<= 10 MiB). Automatically base64-encoded into `screenshotBase64sReqs` with `images: 0` on project create.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_file: Option<String>,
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
    "logoFile",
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
    /// DD release_type (1 = release, 2 = beta, 3 = alpha).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 3))]
    pub release_type: Option<u64>,
    /// Resource name.
    pub name: String,
    /// Release version; alternatively `latest_version.version`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<DdLatestVersion>,
    /// Local PNG/JPEG/GIF/WebP logo path (<= 10 MiB) automatically uploaded to DD media storage into `logo`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo_file: Option<String>,
    /// Local gallery image paths (<= 10 MiB each, up to 8 combined with `detail_imgs`) automatically uploaded to DD media storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_img_files: Option<Vec<String>>,
    /// Local preview image paths (<= 10 MiB each, up to 8 combined with `display_imgs`) automatically uploaded to DD media storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_img_files: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// DD nested release version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DdLatestVersion {
    /// Release channel (1 = release, 2 = beta, 3 = alpha).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 3))]
    pub release_type: Option<u64>,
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
                    "items": blackbox_game_version_schema()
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
            json!({"version": "1.2.0", "type": "Release", "changelog": "Fixed tooltip errors.",
                "supportedGameVersionsReqs": [{"gameVersion": "12.0.5", "server": "wow_retail"}]})
        },
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Project,
        actions: &[Action::Create],
        artifact: "none",
        description: "ModUs project creation. Supply logoFile (local PNG/JPEG/GIF/WebP path) or \
            screenshotBase64sReqs ({name, screenshotBase64s} with raw base64); images defaults to 0 \
            and synchronizationType defaults to 1. Query category IDs via `lycheedev publish catalog --platform modus`.",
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
        example: || {
            json!({
                "name": "My Addon",
                "summary": "Short description",
                "description": "Full project description",
                "categories": "1000",
                "license": {"type": "MIT"},
                "synchronizationType": 1,
                "images": 0,
                "screenshotBase64sReqs": {
                    "name": "logo.png",
                    "screenshotBase64s": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
                }
            })
        },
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
        description: "ModUs backup rename. target.project is the build number (0-5, including wow_forever) and \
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
        actions: &[Action::Upload, Action::Create],
        artifact: "ZIP archive",
        description: "Create a DD add-on with its first release.",
        schema: || dd_resource_schema(false),
        example: || json!({"name":"My Addon","version":"1.2.0"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::Plugin,
        actions: &[Action::Update],
        artifact: "optional ZIP archive",
        description: "Edit the DD add-on selected by target.id.",
        schema: || dd_resource_schema(true),
        example: || json!({"name":"Renamed Addon"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::WeakAura,
        actions: &[Action::Create],
        artifact: "WeakAura import text file",
        description: "Create a DD string with a name and a decimal version.",
        schema: || dd_string_schema(Action::Create),
        example: || json!({"name":"My Aura","version":"1"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::WeakAura,
        actions: &[Action::Upload],
        artifact: "WeakAura import text file",
        description: "Create a DD string with a name and a decimal version.",
        schema: || dd_string_schema(Action::Upload),
        example: || json!({"name":"My Aura","version":"1"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::WeakAura,
        actions: &[Action::Update],
        artifact: "optional WeakAura import text file",
        description: "Edit the DD string selected by target.id with an increased version.",
        schema: || dd_string_schema(Action::Update),
        example: || json!({"version":"2"}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::Backup,
        actions: &[Action::Upload],
        artifact: "backup ZIP with manifest.json",
        description: "Use publish backup-pack to generate manifest.json plus one ZIP per nonempty component. The manifest supplies game_type, name, item identities, ZIP sizes and MD5 digests. The request accepts empty metadata.",
        schema: dd_backup_schema,
        example: || json!({}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::Share,
        actions: &[Action::Create],
        artifact: "none",
        description: "Publish a share linked to a backup in target.project (game type).",
        schema: || dd_share_schema(false),
        example: || json!({"backup_sn":"81","title":"Raid UI","brief_desc":"Raid layout","desc":"My raid frames","display_imgs":["https://example.org/raid.png"]}),
    },
    Variant {
        platform: PlatformId::Dd,
        resource: Resource::Share,
        actions: &[Action::Update],
        artifact: "none",
        description: "Swap backup_sn to select all components from that backup, or specify selector arrays to choose a subset. An empty array clears that group. On the same backup, omitted groups keep their selection.",
        schema: || dd_share_schema(true),
        example: || json!({"backup_sn":"82","material_names":["Icons"],"font_names":[]}),
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::WeakAura,
        actions: &[Action::Create, Action::Update],
        artifact: "none",
        description: "WeakAura editor configuration for the selected branch, including one to ten HTTPS previews.",
        schema: || {
            let fields = json!({"type":"object","required":["name","encoded","categories"],
               "properties":{"name":{"type":"string","pattern":NON_BLANK},"encoded":{"type":"string","pattern":NON_BLANK},
               "categories":{"type":"array","minItems":1,"items":{"type":"string","pattern":NON_BLANK}},
               "thumbList":{"type":"array","minItems":1,"maxItems":10,"items":{"type":"string","format":"uri"}},
               "screens":{"type":"array","minItems":1,"maxItems":10,"items":{"type":"object","required":["src","thumb"]}}},
               "anyOf":[{"required":["screens"]},{"required":["thumbList"]}]});
            blackbox_configuration(fields)
        },
        example: || json!({"name":"Raid aura","encoded":"!WA:2!example","categories":["raid"],"thumbList":["https://example.org/aura.png"]}),
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::Share,
        actions: &[Action::Create, Action::Update],
        artifact: "none",
        description: "Share selected items from a backup in target.project. A public share requires preview images.",
        schema: || {
            let config = json!({"type":"object","required":["Title","Open"],"properties":{"Title":{"type":"string","pattern":NON_BLANK},"Open":{"type":"boolean"},
                "ThumbList":{"type":"array","maxItems":10},"KnownAddons":{"type":"array"},"WTFList":{"type":"array"}}});
            let mut schema = blackbox_configuration(config);
            schema["anyOf"] = json!([{"required":["ID"]},{"required":["backup_id"]},{"required":["configuration"],"properties":{"configuration":{"required":["ID"]}}}]);
            schema
        },
        example: || json!({"ID":"81","Title":"Raid UI","Open":false,"KnownAddons":[{"ID":"23"}]}),
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::Backup,
        actions: &[Action::Create, Action::Upload],
        artifact: "ZIP archive or a KnownAddons selection",
        description: "Create a configuration backup for target.project (branch).",
        schema: || {
            json!({"type":"object","properties":{"name":{"type":"string"},"file_type":{"enum":["unknownModules","materials","fonts","wtf"]},
             "KnownAddons":{"type":"array","items":{"type":"object"}},"Strategies":{"type":"array","items":{"type":"object"}}}})
        },
        example: || json!({"name":"Raid UI","KnownAddons":[{"ID":"23"}]}),
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::Plugin,
        actions: &[Action::Create],
        artifact: "ZIP archive or metadata.packageUrl",
        description: "Submit a new plugin with either iconFile or a Heybox-hosted iconUrl. Modified plugins require 1 to 10 authorization images across proofFiles and proofUrls.",
        schema: || {
            json!({"type":"object","required":["mode","pluginName","pluginSummary","type","versionName","categoryIds","gameVersionIds"],
            "properties":{"mode":{"enum":["ORIGINAL","MODIFIED"]},"pluginName":{"type":"string","maxLength":24},"pluginSummary":{"type":"string","maxLength":80},
            "iconFile":blackbox_local_image_schema(),"iconUrl":blackbox_image_url_schema(),"packageUrl":{"type":"string","format":"uri"},"type":{"type":"integer","minimum":1,"maximum":3},
            "versionName":{"type":"string","pattern":NON_BLANK},"categoryIds":{"type":"array","minItems":1},"gameVersionIds":{"type":"array","minItems":1,"items":blackbox_game_version_schema()},
            "proofUrls":{"type":"array","maxItems":10,"items":blackbox_image_url_schema()},
            "proofFiles":{"type":"array","maxItems":10,"items":blackbox_local_image_schema()}},
            "oneOf":[{"required":["iconUrl"]},{"required":["iconFile"]}],
            "if":{"properties":{"mode":{"const":"MODIFIED"}}},
            "then":{"anyOf":[{"required":["proofFiles"],"properties":{"proofFiles":{"minItems":1}}},
                             {"required":["proofUrls"],"properties":{"proofUrls":{"minItems":1}}}]},
            "else":{"properties":{"proofFiles":{"maxItems":0},"proofUrls":{"maxItems":0}}}})
        },
        example: || {
            json!({"mode":"ORIGINAL","pluginName":"Raid frames","pluginSummary":"Shows raid frames","iconUrl":"https://wow.max-c.com/wow/img/example-icon.png","type":1,
            "versionName":"1.0","categoryIds":[1],"gameVersionIds":[23],"packageUrl":"https://example.org/plugin.zip"})
        },
    },
    Variant {
        platform: PlatformId::Blackbox,
        resource: Resource::Project,
        actions: &[Action::Update],
        artifact: "none",
        description: "Update the module whose ID matches both target.project and target.id. Supply logoFile or a Heybox-hosted logoUrl to replace an external icon.",
        schema: || {
            json!({"type":"object","required":["name"],"properties":{"name":{"type":"string","pattern":NON_BLANK},"type":{"enum":[1,9]},
            "desc":{"type":"string"},"official":{"type":"string"},"officialUrl":{"type":"string"},"logoUrl":blackbox_image_url_schema(),"logoFile":blackbox_local_image_schema(),
            "categoryIds":{"type":"array"},"coreFolders":{"oneOf":[{"type":"string"},{"type":"array","items":{"type":"string"}}]}},
            "not":{"required":["logoUrl","logoFile"]}})
        },
        example: || json!({"name":"Raid frames"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::WeakAura,
        actions: &[Action::Create],
        artifact: "optional UTF-8 import text instead of codeText",
        description: "Create an import for the selected build with a title, version and code.",
        schema: || modus_content_schema(&["title", "version"], Resource::WeakAura),
        example: || json!({"title":"Raid aura","version":"1.0","codeText":"!WA:2!example"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::WeakAura,
        actions: &[Action::Update],
        artifact: "optional UTF-8 import text instead of codeText",
        description: "Edit an import or publish a new version for target.id.",
        schema: || modus_content_schema(&[], Resource::WeakAura),
        example: || json!({"title":"Updated aura"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Share,
        actions: &[Action::Create],
        artifact: "none",
        description: "Create a share linked to a backup in the selected build.",
        schema: || modus_content_schema(&["title", "backupId"], Resource::Share),
        example: || json!({"title":"Raid UI","backupId":81}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Share,
        actions: &[Action::Update],
        artifact: "none",
        description: "Edit fields on the selected share.",
        schema: || modus_content_schema(&[], Resource::Share),
        example: || json!({"title":"Updated raid UI"}),
    },
    Variant {
        platform: PlatformId::Modus,
        resource: Resource::Backup,
        actions: &[Action::Create, Action::Upload],
        artifact: "JSON manifest or metadata.manifestPath",
        description: "Create a configuration backup for build 0-5 (including wow_forever).",
        schema: || {
            let mut properties = json!({"backupName":{"type":"string","pattern":NON_BLANK},"serverType":{"type":"integer","minimum":0,"maximum":5},
                "manifestPath":{"type":"string","pattern":NON_BLANK}});
            for field in [
                "knownAddonsNum",
                "fontNum",
                "materialNum",
                "modifiedNum",
                "unknownAddonsNum",
                "wtfNum",
                "fileSize",
            ] {
                properties[field] = json!({"type":"integer","minimum":0});
            }
            for field in [
                "knownAddons",
                "modifiedCosInfo",
                "unknownAddons",
                "materialCosInfo",
                "wtfAccounts",
                "fonts",
            ] {
                properties[field] = json!({"type":"string","description":"JSON-encoded value"});
            }
            json!({"type":"object","required":["backupName"],"properties":properties,"additionalProperties":false})
        },
        example: || json!({"backupName":"Raid UI","manifestPath":"backups/layout.json"}),
    },
];

fn blackbox_configuration(fields: Value) -> Value {
    json!({"type":"object","if":{"required":["configuration"]},"then":{"properties":{"configuration":fields}},"else":fields})
}

fn modus_content_schema(required: &[&str], resource: Resource) -> Value {
    let mut properties = json!({});
    for field in ["title", "content", "contentText", "imageUrl", "tags"] {
        properties[field] = json!({"type":"string"});
    }
    for field in [
        "isPaid",
        "isPublic",
        "price",
        "shareType",
        "synchronizationType",
        "platform",
        "subType",
    ] {
        properties[field] = json!({"type":"integer","minimum":0});
    }
    properties["addonsId"] = json!({"type":["integer","string"]});
    properties["requiredTierId"] = json!({"type":["integer","string","null"]});
    if resource == Resource::WeakAura {
        for field in ["codeText", "version", "supportAddon", "changelog"] {
            properties[field] = json!({"type":"string"});
        }
        properties["filePath"] = json!({"const":""});
    } else {
        properties["backupId"] = json!({"anyOf":[{"type":"integer","minimum":1},{"type":"string","pattern":"^[1-9][0-9]*$"}]});
        properties["excludeWtf"] = json!({"enum":[true,false,0,1,"0","1"]});
        properties["accountName"] = json!({"type":"string"});
        properties["roleName"] = json!({"type":"string"});
    }
    json!({"type":"object","required":required,"properties":properties,"additionalProperties":false})
}

fn dd_string_schema(action: Action) -> Value {
    let required = if action == Action::Update {
        vec!["version"]
    } else {
        vec!["name", "version"]
    };
    let version = if action == Action::Upload {
        r"^[0-9]{1,80}(\.0)?$"
    } else {
        "^[0-9]{1,80}$"
    };
    json!({"type":"object","required":required,"properties":{
        "name":{"type":"string","pattern":NON_BLANK},
        "version":{"type":"string","pattern":version}
    }, "not":{"anyOf":[{"required":["sn"]},{"required":["share_sn"]}]}})
}

fn dd_resource_schema(update: bool) -> Value {
    let mut schema = inline::<DdResourceMetadata>();
    refine(&mut schema, "name", json!({"pattern": NON_BLANK}));
    let version = json!({"type":"string","pattern":NON_BLANK});
    let channel = json!({"enum":[1,2,3,"1","2","3","release","stable","beta","alpha"]});
    schema["properties"]["version"] = version.clone();
    schema["properties"]["release_type"] = channel.clone();
    schema["properties"]["latest_version"] =
        json!({"type":"object","properties":{"version":version,"release_type":channel}});
    if update {
        schema["required"] = json!([]);
    } else {
        schema["anyOf"] = json!([{"required": ["version"]}, {"required": ["latest_version"],"properties":{"latest_version":{"required":["version"]}}}]);
    }
    schema["not"] = json!({"anyOf":[{"required":["sn"]},{"required":["share_sn"]}]});
    schema
}

fn blackbox_image_url_schema() -> Value {
    json!({"type":"string","format":"uri","pattern":r"^https://wow\.max-c\.com/wow/img/[^?#]+$",
        "description":"Heybox-uploaded image URL under https://wow.max-c.com/wow/img/..."})
}

fn blackbox_local_image_schema() -> Value {
    json!({"type":"string","pattern":NON_BLANK,"description":"Local PNG, JPEG, GIF or WebP path (up to 10 MiB), automatically uploaded to Blackbox COS."})
}

fn blackbox_game_version_schema() -> Value {
    json!({"anyOf":[{"type":"integer","minimum":0,"maximum":u64::MAX},
        {"type":"string","minLength":1,"maxLength":128,"pattern":"^[A-Za-z0-9._-]+$","not":{"pattern":r"\.\."}}]})
}

fn dd_backup_schema() -> Value {
    let mut manifest = inline::<crate::platforms::dd::backup::DdBackupManifest>();
    // Generated from Interface/Icons/demo.txt containing the two bytes "DD".
    manifest["examples"] = json!([{
        "game_type":7,"name":"Raid UI",
        "known_addon":{"items":[],"md5":"","size":0},
        "unknown_addon":{"items":[],"md5":"","size":0,"dir_md5":{}},
        "material":{"items":[{"name":"Icons","desc":""}],"size":130,"md5":"fd61929c8ff91a74bfe1b55d61b959c3","dir_md5":{"Icons":"630de6ec754bffd4967f5b527e2bee62"}},
        "font":{"items":[],"md5":"","size":0,"dir_md5":{}},
        "wtf":{"accounts":[],"md5":"","size":0}
    }]);
    json!({"type":"object","x-artifact-files":{"manifest.json":manifest}})
}

fn dd_share_schema(update: bool) -> Value {
    let mut schema = json!({"type":"object","minProperties":1,
    "not":{"anyOf":[{"required":["sn"]},{"required":["share_sn"]}]},
    "properties":{
        "display_imgs":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string","pattern":NON_BLANK}},
        "display_img_files":{"type":"array","minItems":1,"maxItems":8,"items":{"type":"string","pattern":NON_BLANK}},
        "need_buy":{"enum":[0,1,"0","1",true,false]}
    }});
    use crate::platforms::dd::{DD_SHARE_WRITABLE_FIELDS, share::GROUPS};
    let selectors =
        json!({"type":"array","uniqueItems":true,"items":{"type":"string","pattern":NON_BLANK}});
    let props = schema["properties"]
        .as_object_mut()
        .expect("share schema has properties");
    for &field in DD_SHARE_WRITABLE_FIELDS {
        props.entry(field).or_insert_with(|| match field {
            "jump_room" | "sync_room" | "need_anchor_vip" | "with_associate" => {
                json!({"type":"boolean"})
            }
            "vip_levels"
            | "detail_imgs"
            | "category_ids"
            | "second_category_ids" => json!({"type":"array"}),
            "associated_acts" => json!({"type":"array","items":{"type":"object","properties":{"sn":{"type":"string","pattern":NON_BLANK},"act_type":{"enum":["addon","share","wa"]}},"required":["sn","act_type"]}}),
            "price_fen" => json!({"type":"integer","minimum":0}),
            "name"|"description"|"html_desc"|"update_desc"|"channel_id"|"channel_type"|"room_id"|"creation_statement"|"buy_life_type"|"share_code_life_type"|"video_url"|"remark" => json!({"type":"string"}),
            "scope" => json!({"enum":["private","public"]}),
            _ => json!({}),
        });
    }
    props.insert(
        "detail_img_files".into(),
        json!({"type":"array","maxItems":8,"items":{"type":"string","pattern":NON_BLANK}}),
    );
    let mut conflicts = Vec::new();
    for group in &GROUPS {
        props.insert(group.name.into(),json!({"type":["object","null"],"properties":{"items":{"type":"array"},"inner_version":{"type":"object"}}}));
        let mut ids = selectors.clone();
        if group.name == "known_addon" {
            ids["items"] = json!({"oneOf":[{"type":"integer","minimum":0},{"type":"string","pattern":NON_BLANK}]});
        }
        ids["description"] = json!(format!(
            "Select {} items from backup detail by unique identity. An empty array clears this group.",
            group.name
        ));
        props.insert(group.selector.into(), ids);
        let mut updates = selectors.clone();
        updates["description"] = json!("Increment inner_version for these selected items.");
        props.insert(group.updates.into(), updates);
        conflicts.extend([
            json!({"required":[group.name,group.selector]}),
            json!({"required":[group.name,group.updates]}),
        ]);
    }
    props.insert(
        "wtf".into(),
        json!({"type":["object","null"],"properties":{"accounts":{"type":"array"}}}),
    );
    let mut roles = selectors.clone();
    roles["description"] = json!(
        "Select WTF roles by account/server/name, backup-bound wtf_ hash, or unambiguous role id."
    );
    props.insert("wtf_role_ids".into(), roles);
    conflicts.push(json!({"required":["wtf","wtf_role_ids"]}));
    props.insert("retail_ui_config".into(),json!({
        "description":"Retail (10001) layouts. Use account/name or em_/cd_ selectors. Select one default among at most five edit layouts and at most one cooldown per spec_tag. Null clears layouts.",
        "type":["object","null"],"properties":{
            "edit_mode_selectors":{"type":"array","uniqueItems":true,"maxItems":5,"items":selectors["items"]},
            "cool_down_selectors":selectors,"default_edit_mode_selector":{"type":"string","pattern":NON_BLANK},
            "enable_dd_setup_wizard":{"type":"boolean"},"edit_mode":{"type":"object"},"cool_down":{"type":"object"}
        }
    }));
    schema["not"]["anyOf"]
        .as_array_mut()
        .expect("share exclusion list")
        .extend(conflicts);
    for key in ["backup_sn", "title", "brief_desc", "desc"] {
        schema["properties"][key] = json!({"type":"string","pattern":NON_BLANK});
    }
    if !update {
        schema["required"] = json!(["backup_sn", "title", "brief_desc", "desc"]);
        schema["anyOf"] = json!([
            {"required": ["display_imgs"]},
            {"required": ["display_img_files"]}
        ]);
    }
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
