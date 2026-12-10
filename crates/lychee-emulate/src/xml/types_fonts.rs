// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_fonts.rs, GPL-3.0-only).
use serde::Deserialize;

xml_options! {
    /// Font definition.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct FontXml {
        name: String => "@name";
        inherits: String => "@inherits";
        is_virtual: bool => "@virtual";
        font: String => "@font";
        height: f32 => "@height";
        outline: String => "@outline";
        justify_h: String => "@justifyH";
        justify_v: String => "@justifyV";
        /// `<Shadow>` child: offset and colour. Blizzard's shadowed system fonts
        /// (`SystemFont_Shadow_*`) carry it here, and every `GameFont*` inherits
        /// from one of them, so dropping it flattens nearly all UI text.
        shadow: crate::xml::ShadowXml => "Shadow";
        /// `<Color>` child: the text colour every FontString inheriting the font
        /// starts with. `GameFontNormal` and its small/large siblings carry
        /// `color="NORMAL_FONT_COLOR"`, the number fonts explicit r/g/b.
        color: crate::xml::ColorXml => "Color";
    }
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
