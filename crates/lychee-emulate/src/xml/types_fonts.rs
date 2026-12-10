// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_fonts.rs, GPL-3.0-only).
use serde::Deserialize;

/// Font definition.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct FontXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "@inherits", skip_serializing_if = "Option::is_none")]
    pub inherits: Option<String>,
    #[serde(rename = "@virtual", skip_serializing_if = "Option::is_none")]
    pub is_virtual: Option<bool>,
    #[serde(rename = "@font", skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(rename = "@height", skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    #[serde(rename = "@outline", skip_serializing_if = "Option::is_none")]
    pub outline: Option<String>,
    #[serde(rename = "@justifyH", skip_serializing_if = "Option::is_none")]
    pub justify_h: Option<String>,
    #[serde(rename = "@justifyV", skip_serializing_if = "Option::is_none")]
    pub justify_v: Option<String>,
    /// `<Shadow>` child: offset and colour. Blizzard's shadowed system fonts
    /// (`SystemFont_Shadow_*`) carry it here, and every `GameFont*` inherits
    /// from one of them, so dropping it flattens nearly all UI text.
    #[serde(rename = "Shadow", skip_serializing_if = "Option::is_none")]
    pub shadow: Option<crate::xml::ShadowXml>,
    /// `<Color>` child: the text colour every FontString inheriting the font
    /// starts with. `GameFontNormal` and its small/large siblings carry
    /// `color="NORMAL_FONT_COLOR"`, the number fonts explicit r/g/b.
    #[serde(rename = "Color", skip_serializing_if = "Option::is_none")]
    pub color: Option<crate::xml::ColorXml>,
}

/// FontFamily definition - collection of fonts for different alphabets.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct FontFamilyXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "@virtual", skip_serializing_if = "Option::is_none")]
    pub is_virtual: Option<bool>,
    #[serde(rename = "Member", default)]
    pub members: Vec<FontFamilyMemberXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct FontFamilyMemberXml {
    #[serde(rename = "@alphabet", skip_serializing_if = "Option::is_none")]
    pub alphabet: Option<String>,
    #[serde(rename = "Font", skip_serializing_if = "Option::is_none")]
    pub font: Option<FontXml>,
}
