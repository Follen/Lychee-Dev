// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_elements.rs, GPL-3.0-only).
//! XML element type definitions: layers, textures, fontstrings, etc.

use serde::{Deserialize, Deserializer};

use super::types::FrameXml;
use super::types_support::{
    AbsDimensionXml, AnchorsXml, AnimationsXml, ColorXml, KeyValuesXml, ScriptsXml, SizeXml,
};

/// Layers container (for textures and font strings).
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct LayersXml {
    #[serde(rename = "Layer", default)]
    pub layers: Vec<LayerXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct LayerXml {
    #[serde(rename = "@level", skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(
        rename = "@textureSubLevel",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub texture_sub_level: Option<i32>,
    #[serde(rename = "$value", default)]
    pub elements: Vec<LayerElement>,
}

impl LayerXml {
    /// Get all Texture elements in this layer (includes MaskTextures — they
    /// need to exist as child widgets so Lua code can reference them via parentKey).
    /// Returns (texture, is_mask, is_line) triples.
    pub fn textures(&self) -> impl Iterator<Item = (&TextureXml, bool, bool)> {
        self.elements.iter().filter_map(|e| match e {
            LayerElement::Texture(t) => Some((t, false, false)),
            LayerElement::Line(t) => Some((t, false, true)),
            LayerElement::MaskTexture(t) => Some((t, true, false)),
            _ => None,
        })
    }

    /// Get all FontString elements in this layer.
    pub fn font_strings(&self) -> impl Iterator<Item = &FontStringXml> {
        self.elements.iter().filter_map(|e| match e {
            LayerElement::FontString(f) => Some(f),
            _ => None,
        })
    }
}

/// Elements that can appear inside a Layer.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub enum LayerElement {
    Texture(TextureXml),
    #[serde(alias = "Fontstring")]
    FontString(FontStringXml),
    Line(TextureXml),
    MaskTexture(TextureXml),
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct TextureXml {
        name: String => "@name";
        inherits: String => "@inherits";
        parent_key: String => "@parentKey", alias = "@parentkey";
        file: String => "@file";
        atlas: String => "@atlas";
        use_atlas_size: bool => "@useAtlasSize";
        is_virtual: bool => "@virtual";
        mixin: String => "@mixin";
        texel_snapping_bias: String => "@texelSnappingBias";
        snap_to_pixel_grid: String => "@snapToPixelGrid";
        horiz_tile: bool => "@horizTile";
        vert_tile: bool => "@vertTile";
        h_wrap_mode: String => "@hWrapMode";
        v_wrap_mode: String => "@vWrapMode";
        thickness: f32 => "@thickness";
        hidden: bool => "@hidden";
        alpha: f32 => "@alpha";
        scale: f32 => "@scale";
        alpha_mode: String => "@alphaMode";
        blend_mode: String => "@blendMode";
        set_all_points: bool => "@setAllPoints";
        parent_array: String => "@parentArray";
        size: SizeXml => "Size";
        anchors: AnchorsXml => "Anchors";
        color: ColorXml => "Color";
        gradient: crate::xml::GradientXml => "Gradient";
        animations: AnimationsXml => "Animations";
        scripts: ScriptsXml => "Scripts";
        key_values: KeyValuesXml => "KeyValues";
        /// Texture coordinates (left, right, top, bottom) for UV mapping.
        tex_coords: TexCoordsXml => "TexCoords";
        /// MaskedTextures — declares which sibling textures this mask applies to.
        masked_textures: MaskedTexturesXml => "MaskedTextures";
    }
}

impl TextureXml {
    /// Effective blend mode from either WoW XML spelling.
    pub fn effective_blend_mode(&self) -> Option<&str> {
        self.blend_mode.as_deref().or(self.alpha_mode.as_deref())
    }

    pub fn wants_horiz_tile(&self) -> bool {
        self.horiz_tile == Some(true)
            || self
                .h_wrap_mode
                .as_deref()
                .is_some_and(|mode| mode.eq_ignore_ascii_case("REPEAT"))
    }

    pub fn wants_vert_tile(&self) -> bool {
        self.vert_tile == Some(true)
            || self
                .v_wrap_mode
                .as_deref()
                .is_some_and(|mode| mode.eq_ignore_ascii_case("REPEAT"))
    }
}

xml_options! {
    /// TexCoords element with left/right/top/bottom UV coordinates.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct TexCoordsXml {
        left: f32 => "@left";
        right: f32 => "@right";
        top: f32 => "@top";
        bottom: f32 => "@bottom";
        rect: TexCoordsRectXml => "Rect";
    }
}

xml_options! {
    /// Rect child for TexCoords — corner-based UV coordinates.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct TexCoordsRectXml {
        ul_x: f32 => "@ULx";
        ul_y: f32 => "@ULy";
        ll_x: f32 => "@LLx";
        ll_y: f32 => "@LLy";
        ur_x: f32 => "@URx";
        ur_y: f32 => "@URy";
        lr_x: f32 => "@LRx";
        lr_y: f32 => "@LRy";
    }
}

/// Container for MaskedTexture entries inside a MaskTexture element.
#[derive(Debug, Default, Clone)]
pub struct MaskedTexturesXml {
    pub entries: Vec<MaskedTextureEntryXml>,
}

impl serde::Serialize for MaskedTexturesXml {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        enum Node<'a> {
            MaskedTexture(&'a MaskedTextureEntryXml),
        }
        #[derive(serde::Serialize)]
        struct Nodes<'a> {
            #[serde(rename = "$value")]
            nodes: Vec<Node<'a>>,
        }
        Nodes {
            nodes: self.entries.iter().map(Node::MaskedTexture).collect(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MaskedTexturesXml {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct RawMaskedTexturesXml {
            #[serde(rename = "$value", default)]
            nodes: Vec<MaskedTextureNodeXml>,
        }

        let raw = RawMaskedTexturesXml::deserialize(deserializer)?;
        let entries = raw
            .nodes
            .into_iter()
            .filter_map(|node| match node {
                MaskedTextureNodeXml::MaskedTexture(entry) => Some(entry),
                MaskedTextureNodeXml::Text(text) => {
                    drop(text);
                    None
                }
            })
            .collect();

        Ok(Self { entries })
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
enum MaskedTextureNodeXml {
    #[serde(rename = "MaskedTexture")]
    MaskedTexture(MaskedTextureEntryXml),
    #[serde(rename = "$text")]
    Text(String),
}

/// A single MaskedTexture entry referencing a sibling texture by childKey.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct MaskedTextureEntryXml {
    #[serde(rename = "@childKey", skip_serializing_if = "Option::is_none")]
    pub child_key: Option<String>,
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct FontStringXml {
        spacing: f32 => "@spacing";
        name: String => "@name";
        parent_key: String => "@parentKey", alias = "@parentkey";
        inherits: String => "@inherits";
        font: String => "@font";
        mixin: String => "@mixin";
        is_virtual: bool => "@virtual";
        hidden: bool => "@hidden";
        alpha: f32 => "@alpha";
        text: String => "@text";
        justify_h: String => "@justifyH";
        justify_v: String => "@justifyV";
        @fields {
            #[serde(rename = "Size", default)]
            pub size: Vec<SizeXml>,
            #[serde(rename = "Anchors", skip_serializing_if = "Option::is_none")]
            pub anchors: Option<AnchorsXml>,
            #[serde(rename = "Color", skip_serializing_if = "Option::is_none")]
            pub color: Option<ColorXml>,
            #[serde(rename = "Shadow", skip_serializing_if = "Option::is_none")]
            pub shadow: Option<ShadowXml>,
            #[serde(rename = "Animations", skip_serializing_if = "Option::is_none")]
            pub animations: Option<AnimationsXml>,
            #[serde(rename = "Scripts", skip_serializing_if = "Option::is_none")]
            pub scripts: Option<ScriptsXml>,
            #[serde(rename = "KeyValues", skip_serializing_if = "Option::is_none")]
            pub key_values: Option<KeyValuesXml>,
            #[serde(rename = "@setAllPoints", skip_serializing_if = "Option::is_none")]
            pub set_all_points: Option<bool>,
            #[serde(rename = "@parentArray", skip_serializing_if = "Option::is_none")]
            pub parent_array: Option<String>,
            #[serde(rename = "@wordwrap", skip_serializing_if = "Option::is_none")]
            pub word_wrap: Option<bool>,
            #[serde(rename = "@maxLines", skip_serializing_if = "Option::is_none")]
            pub max_lines: Option<u32>,
            #[serde(rename = "@smoothScaling", skip_serializing_if = "Option::is_none")]
            pub smooth_scaling: Option<bool>,
            #[serde(rename = "FontHeight", skip_serializing_if = "Option::is_none")]
            pub font_height: Option<FontHeightXml>,
        }
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct FontHeightXml {
    #[serde(rename = "@val", skip_serializing_if = "Option::is_none")]
    pub val: Option<f32>,
    #[serde(rename = "AbsValue", skip_serializing_if = "Option::is_none")]
    pub abs_value: Option<AbsValueXml>,
}

impl FontHeightXml {
    pub fn value(&self) -> Option<f32> {
        self.val.or_else(|| self.abs_value.as_ref()?.val)
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct AbsValueXml {
    #[serde(rename = "@val", skip_serializing_if = "Option::is_none")]
    pub val: Option<f32>,
}

/// Shadow element for FontStrings - contains offset and color.
#[derive(Debug, serde::Serialize, Deserialize, Clone, Default)]
pub struct ShadowXml {
    #[serde(rename = "Offset", skip_serializing_if = "Option::is_none")]
    pub offset: Option<ShadowOffsetXml>,
    #[serde(rename = "Color", skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorXml>,
}

xml_options! {
    /// Shadow offset - can have direct x/y attributes or nested AbsDimension.
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct ShadowOffsetXml {
        x: f32 => "@x";
        y: f32 => "@y";
        abs_dimension: AbsDimensionXml => "AbsDimension";
    }
}

impl ShadowOffsetXml {
    /// Get the x offset, preferring direct attribute over nested AbsDimension.
    pub fn x(&self) -> f32 {
        self.x
            .or_else(|| self.abs_dimension.as_ref().and_then(|d| d.x))
            .unwrap_or(0.0)
    }

    /// Get the y offset, preferring direct attribute over nested AbsDimension.
    pub fn y(&self) -> f32 {
        self.y
            .or_else(|| self.abs_dimension.as_ref().and_then(|d| d.y))
            .unwrap_or(0.0)
    }
}

/// Child frames container - can contain any frame-like element.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct FramesXml {
    #[serde(rename = "$value", default)]
    pub elements: Vec<FrameElement>,
}

frame_elements! {
    /// Frame-like elements that can appear inside a <Frames> container.
    FrameElement {}
}

/// Resolve a WoW XML tag to its runtime widget type and optional intrinsic name.
pub fn widget_type_for_tag(tag: &str) -> Option<(&'static str, Option<&'static str>)> {
    macro_rules! widget_tags {
        (direct: [$($direct:literal),*]; $($base:literal => [$($intrinsic:literal),*]);*) => {
            match tag {
                $($direct => Some(($direct, None)),)*
                $($($intrinsic => Some(($base, Some($intrinsic))),)*)*
                "DressUpModel" => Some(("PlayerModel", None)),
                "TaxiRouteFrame" | "ModelFFX" | "UiCamera" | "UIThemeContainerFrame"
                    | "MapScene" | "Line" | "WorldFrame" => Some(("Frame", None)),
                _ => None,
            }
        };
    }
    widget_tags! {
        direct: [
            "Frame", "Button", "CheckButton", "EditBox", "ScrollFrame",
            "Slider", "StatusBar", "Cooldown", "GameTooltip", "ColorSelect",
            "Model", "ModelScene", "MessageFrame", "SimpleHTML", "Minimap",
            "EventFrame", "UnitPositionFrame", "OffScreenFrame", "Checkout", "FogOfWarFrame",
            "QuestPOIFrame", "ArchaeologyDigSiteFrame", "ScenarioPOIFrame", "Browser", "MovieFrame",
            "CinematicModel", "TabardModel", "PlayerModel"
        ];
        "Frame" => ["AuraContainer", "ManagedAuraContainer"];
        "Button" => ["AuraButton", "ItemButton", "DropdownButton", "DropDownToggleButton", "EventButton", "ContainedAlertFrame"];
        "EditBox" => ["EventEditBox"];
        "ScrollFrame" => ["EventScrollFrame"];
        "MessageFrame" => ["ScrollingMessageFrame"]
    }
}

/// Resolve an XML tag for instantiation by the selected client.
pub fn widget_type_for_profile(
    tag: &str,
    profile: &crate::RuntimeProfile,
) -> Option<(&'static str, Option<&'static str>)> {
    if !profile.caps.aura_containers
        && matches!(tag, "AuraContainer" | "ManagedAuraContainer" | "AuraButton")
    {
        return None;
    }
    widget_type_for_tag(tag)
}

#[cfg(test)]
mod tests {
    use super::widget_type_for_tag;

    #[test]
    fn widget_type_for_tag_preserves_alias_widgets() {
        assert_eq!(
            widget_type_for_tag("EventFrame"),
            Some(("EventFrame", None))
        );
        assert_eq!(
            widget_type_for_tag("FogOfWarFrame"),
            Some(("FogOfWarFrame", None))
        );
    }

    #[test]
    fn widget_type_for_tag_maps_intrinsic_widget_aliases() {
        assert_eq!(
            widget_type_for_tag("ItemButton"),
            Some(("Button", Some("ItemButton")))
        );
        assert_eq!(
            widget_type_for_tag("EventScrollFrame"),
            Some(("ScrollFrame", Some("EventScrollFrame")))
        );
        assert_eq!(
            widget_type_for_tag("ContainedAlertFrame"),
            Some(("Button", Some("ContainedAlertFrame")))
        );
        assert_eq!(
            widget_type_for_tag("DropDownToggleButton"),
            Some(("Button", Some("DropDownToggleButton")))
        );
        assert_eq!(
            widget_type_for_tag("EventButton"),
            Some(("Button", Some("EventButton")))
        );
    }

    #[test]
    fn widget_type_for_tag_maps_widget_families_and_fallbacks() {
        assert_eq!(
            widget_type_for_tag("DressUpModel"),
            Some(("PlayerModel", None))
        );
        assert_eq!(widget_type_for_tag("MapScene"), Some(("Frame", None)));
        assert_eq!(widget_type_for_tag("UnknownTag"), None);
    }
}

/// Script include (file attribute is optional for inline scripts).
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct ScriptXml {
    #[serde(rename = "@file", skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(rename = "$text", skip_serializing_if = "Option::is_none")]
    pub inline: Option<String>,
}

/// XML include.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct IncludeXml {
    #[serde(rename = "@file")]
    pub file: String,
}

/// Actors container for ModelScene.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ActorsXml {
    #[serde(rename = "Actor", default)]
    pub actors: Vec<ActorXml>,
}

xml_options! {
    /// Actor definition for ModelScene.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct ActorXml {
        name: String => "@name";
        parent_key: String => "@parentKey", alias = "@parentkey";
        mixin: String => "@mixin";
        is_virtual: bool => "@virtual";
    }
}
