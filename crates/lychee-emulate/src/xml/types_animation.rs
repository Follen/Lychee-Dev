// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_animation.rs, GPL-3.0-only).
//! XML animation type definitions.

use serde::Deserialize;

use super::types_support::{ColorXml, KeyValuesXml, ScriptsXml};

/// Animation group definition.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct AnimationGroupXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        rename = "@parentKey",
        alias = "@parentkey",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_key: Option<String>,
    #[serde(rename = "@parentArray", skip_serializing_if = "Option::is_none")]
    pub parent_array: Option<String>,
    #[serde(rename = "@inherits", skip_serializing_if = "Option::is_none")]
    pub inherits: Option<String>,
    #[serde(rename = "@mixin", skip_serializing_if = "Option::is_none")]
    pub mixin: Option<String>,
    #[serde(rename = "@virtual", skip_serializing_if = "Option::is_none")]
    pub is_virtual: Option<bool>,
    #[serde(rename = "@setToFinalAlpha", skip_serializing_if = "Option::is_none")]
    pub set_to_final_alpha: Option<bool>,
    #[serde(rename = "@looping", skip_serializing_if = "Option::is_none")]
    pub looping: Option<String>,
    #[serde(rename = "$value", default)]
    pub elements: Vec<AnimationElement>,
}

/// Elements that can appear inside an AnimationGroup.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub enum AnimationElement {
    Animation(AnimationXml),
    Alpha(AnimationXml),
    Translation(AnimationXml),
    LineTranslation(AnimationXml),
    Rotation(AnimationXml),
    Scale(AnimationXml),
    LineScale(AnimationXml),
    Path(AnimationXml),
    FlipBook(AnimationXml),
    VertexColor(AnimationXml),
    TextureCoordTranslation(AnimationXml),
    RadialProgress(AnimationXml),
    Scripts(Box<ScriptsXml>),
    KeyValues(KeyValuesXml),
    #[serde(other)]
    Unknown,
}

/// Common and type-specific animation attributes retained for shared XML application.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct AnimationXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "@inherits", skip_serializing_if = "Option::is_none")]
    pub inherits: Option<String>,
    #[serde(rename = "@virtual", skip_serializing_if = "Option::is_none")]
    pub is_virtual: Option<bool>,
    #[serde(rename = "Scripts", skip_serializing_if = "Option::is_none")]
    pub scripts: Option<Box<ScriptsXml>>,
    #[serde(rename = "KeyValues", skip_serializing_if = "Option::is_none")]
    pub key_values: Option<KeyValuesXml>,
    #[serde(
        rename = "@parentKey",
        alias = "@parentkey",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_key: Option<String>,
    #[serde(rename = "@childKey", skip_serializing_if = "Option::is_none")]
    pub child_key: Option<String>,
    #[serde(rename = "@target", skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(rename = "@targetKey", skip_serializing_if = "Option::is_none")]
    pub target_key: Option<String>,
    #[serde(rename = "@duration", skip_serializing_if = "Option::is_none")]
    pub duration: Option<f32>,
    #[serde(rename = "@order", skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    #[serde(rename = "@startDelay", skip_serializing_if = "Option::is_none")]
    pub start_delay: Option<f32>,
    #[serde(rename = "@endDelay", skip_serializing_if = "Option::is_none")]
    pub end_delay: Option<f32>,
    #[serde(rename = "@smoothing", skip_serializing_if = "Option::is_none")]
    pub smoothing: Option<String>,
    // Alpha
    #[serde(rename = "@fromAlpha", skip_serializing_if = "Option::is_none")]
    pub from_alpha: Option<f32>,
    #[serde(rename = "@toAlpha", skip_serializing_if = "Option::is_none")]
    pub to_alpha: Option<f32>,
    // VertexColor
    #[serde(rename = "StartColor", skip_serializing_if = "Option::is_none")]
    pub start_color: Option<ColorXml>,
    #[serde(rename = "EndColor", skip_serializing_if = "Option::is_none")]
    pub end_color: Option<ColorXml>,
    // Translation
    #[serde(rename = "@offsetX", skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f32>,
    #[serde(rename = "@offsetY", skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f32>,
    // Scale
    #[serde(rename = "@scaleX", skip_serializing_if = "Option::is_none")]
    pub scale_x: Option<f32>,
    #[serde(rename = "@scaleY", skip_serializing_if = "Option::is_none")]
    pub scale_y: Option<f32>,
    #[serde(rename = "@fromScaleX", skip_serializing_if = "Option::is_none")]
    pub from_scale_x: Option<f32>,
    #[serde(rename = "@fromScaleY", skip_serializing_if = "Option::is_none")]
    pub from_scale_y: Option<f32>,
    #[serde(rename = "@toScaleX", skip_serializing_if = "Option::is_none")]
    pub to_scale_x: Option<f32>,
    #[serde(rename = "@toScaleY", skip_serializing_if = "Option::is_none")]
    pub to_scale_y: Option<f32>,
    // Rotation
    #[serde(rename = "@degrees", skip_serializing_if = "Option::is_none")]
    pub degrees: Option<f32>,
    #[serde(rename = "@radians", skip_serializing_if = "Option::is_none")]
    pub radians: Option<f32>,
    // FlipBook
    #[serde(rename = "@flipBookRows", skip_serializing_if = "Option::is_none")]
    pub flip_book_rows: Option<u32>,
    #[serde(rename = "@flipBookColumns", skip_serializing_if = "Option::is_none")]
    pub flip_book_columns: Option<u32>,
    #[serde(rename = "@flipBookFrames", skip_serializing_if = "Option::is_none")]
    pub flip_book_frames: Option<u32>,
    // TextureCoordTranslation
    #[serde(rename = "@offsetU", skip_serializing_if = "Option::is_none")]
    pub offset_u: Option<f32>,
    #[serde(rename = "@offsetV", skip_serializing_if = "Option::is_none")]
    pub offset_v: Option<f32>,
    // RadialProgress
    #[serde(rename = "@fromPercent", skip_serializing_if = "Option::is_none")]
    pub from_percent: Option<f32>,
    #[serde(rename = "@toPercent", skip_serializing_if = "Option::is_none")]
    pub to_percent: Option<f32>,
    // Path
    #[serde(rename = "@curve", skip_serializing_if = "Option::is_none")]
    pub curve: Option<String>,
    // Child elements; support depends on the corresponding simulator animation methods.
    #[serde(rename = "Origin", skip_serializing_if = "Option::is_none")]
    pub origin: Option<OriginXml>,
    #[serde(rename = "ControlPoints", skip_serializing_if = "Option::is_none")]
    pub control_points: Option<ControlPointsXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct OriginXml {
    #[serde(rename = "@point", skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(rename = "@x", skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(rename = "@y", skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ControlPointsXml {
    #[serde(rename = "ControlPoint", default)]
    pub points: Vec<ControlPointXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ControlPointXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "@offsetX", skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f32>,
    #[serde(rename = "@offsetY", skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f32>,
}
