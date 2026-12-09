use lychee_core::{ChannelId, ChannelSpec, ProductId, resolve_channel};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Coarse source family decoupled from publishable `ProductId` so all 6 test
/// channels (`ChannelSpec.product == None`) remain representable cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceFamily {
    Mainline,
    Mists,
    WrathTitan,
    Forever,
    ClassicEra,
    Anniversary,
}

/// Alignment grade between frozen inputs and real client build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentLevel {
    Verified,
    InterfaceOnly,
}

/// Runtime capability flags replacing upstream mutually exclusive `client-*`
/// and cumulative `retail-12-*` compile-time Cargo features.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct ApiCapabilitySet {
    pub secret_values_12_0: bool,
    pub aura_containers: bool,
    pub c_intl_public: bool,
    pub inline_item_effect_parent: bool,
    pub pixel_util_snapping: bool,
    pub housing_apis: bool,
    pub modern_scroll_box: bool,
}

/// Immutable per-session client profile resolved dynamically at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RuntimeProfile {
    pub channel: ChannelId,
    pub product: Option<ProductId>,
    pub source_family: SourceFamily,
    pub build_version: String,
    pub build_number: u32,
    pub interface_version: u32,
    pub locale: String,
    pub caps: ApiCapabilitySet,
    pub rules_digest: String,
    pub alignment: AlignmentLevel,
}

impl RuntimeProfile {
    /// Construct a default runtime profile for any of the 12 Lychee Dev channels.
    pub fn from_channel_alias(
        alias: &str,
        build_version: impl Into<String>,
        build_number: u32,
        interface_version: u32,
        locale: impl Into<String>,
        alignment: AlignmentLevel,
    ) -> Result<Self, lychee_core::ChannelResolveError> {
        let spec = resolve_channel(alias)?;
        Ok(Self::from_channel_spec(
            &spec,
            build_version,
            build_number,
            interface_version,
            locale,
            alignment,
        ))
    }

    pub fn from_channel_spec(
        spec: &ChannelSpec,
        build_version: impl Into<String>,
        build_number: u32,
        interface_version: u32,
        locale: impl Into<String>,
        alignment: AlignmentLevel,
    ) -> Self {
        let source_family = match spec.id {
            ChannelId::Retail | ChannelId::Ptr | ChannelId::Ptr2 | ChannelId::Beta => {
                SourceFamily::Mainline
            }
            ChannelId::Classic | ChannelId::ClassicPtr | ChannelId::ClassicBeta => {
                SourceFamily::Mists
            }
            ChannelId::Titan => SourceFamily::WrathTitan,
            ChannelId::Forever => SourceFamily::Forever,
            ChannelId::ClassicEra | ChannelId::ClassicEraPtr => SourceFamily::ClassicEra,
            ChannelId::Anniversary => SourceFamily::Anniversary,
        };
        let caps = match source_family {
            SourceFamily::Mainline => ApiCapabilitySet {
                secret_values_12_0: interface_version >= 120_000,
                aura_containers: interface_version >= 120_100,
                c_intl_public: interface_version >= 120_005,
                inline_item_effect_parent: false,
                pixel_util_snapping: true,
                housing_apis: interface_version >= 120_000,
                modern_scroll_box: true,
            },
            SourceFamily::Forever => ApiCapabilitySet {
                secret_values_12_0: false,
                aura_containers: true,
                c_intl_public: false,
                inline_item_effect_parent: false,
                pixel_util_snapping: true,
                housing_apis: true,
                modern_scroll_box: true,
            },
            SourceFamily::Mists
            | SourceFamily::WrathTitan
            | SourceFamily::ClassicEra
            | SourceFamily::Anniversary => ApiCapabilitySet {
                secret_values_12_0: false,
                aura_containers: false,
                c_intl_public: false,
                inline_item_effect_parent: true,
                pixel_util_snapping: true,
                housing_apis: false,
                modern_scroll_box: false,
            },
        };
        let build_version = build_version.into();
        let locale = locale.into();
        let digest_input = format!(
            "{}:{}:{}:{}:{}:{:?}",
            spec.id.as_str(),
            build_version,
            build_number,
            interface_version,
            locale,
            caps
        );
        let rules_digest = blake3::hash(digest_input.as_bytes()).to_hex().to_string();
        Self {
            channel: spec.id,
            product: spec.product,
            source_family,
            build_version,
            build_number,
            interface_version,
            locale,
            caps,
            rules_digest,
            alignment,
        }
    }

    /// Locked calibration profile for the local Retail 12.1.7.71319 zhCN client.
    pub fn retail_default_zhcn() -> Self {
        Self::from_channel_alias(
            "retail",
            "12.1.7",
            71319,
            120_107,
            "zhCN",
            AlignmentLevel::InterfaceOnly,
        )
        .expect("retail channel always resolves")
    }
}
