// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_animation.rs, GPL-3.0-only).
//! XML animation type definitions.

use serde::Deserialize;

use super::types_support::{ColorXml, KeyValuesXml, ScriptsXml};

xml_options! {
    /// Animation group definition.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct AnimationGroupXml {
        name: String => "@name";
        parent_key: String => "@parentKey", alias = "@parentkey";
        parent_array: String => "@parentArray";
        inherits: String => "@inherits";
        mixin: String => "@mixin";
        is_virtual: bool => "@virtual";
        set_to_final_alpha: bool => "@setToFinalAlpha";
        looping: String => "@looping";
        @fields {
            #[serde(rename = "$value", default)]
            pub elements: Vec<AnimationElement>,
        }
    }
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

xml_options! {
    /// Common and type-specific animation attributes retained for shared XML application.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct AnimationXml {
        name: String => "@name";
        inherits: String => "@inherits";
        is_virtual: bool => "@virtual";
        scripts: Box<ScriptsXml> => "Scripts";
        key_values: KeyValuesXml => "KeyValues";
        parent_key: String => "@parentKey", alias = "@parentkey";
        child_key: String => "@childKey";
        target: String => "@target";
        target_key: String => "@targetKey";
        duration: f32 => "@duration";
        order: u32 => "@order";
        start_delay: f32 => "@startDelay";
        end_delay: f32 => "@endDelay";
        smoothing: String => "@smoothing";
        // Alpha
        from_alpha: f32 => "@fromAlpha";
        to_alpha: f32 => "@toAlpha";
        // VertexColor
        start_color: ColorXml => "StartColor";
        end_color: ColorXml => "EndColor";
        // Translation
        offset_x: f32 => "@offsetX";
        offset_y: f32 => "@offsetY";
        // Scale
        scale_x: f32 => "@scaleX";
        scale_y: f32 => "@scaleY";
        from_scale_x: f32 => "@fromScaleX";
        from_scale_y: f32 => "@fromScaleY";
        to_scale_x: f32 => "@toScaleX";
        to_scale_y: f32 => "@toScaleY";
        // Rotation
        degrees: f32 => "@degrees";
        radians: f32 => "@radians";
        // FlipBook
        flip_book_rows: u32 => "@flipBookRows";
        flip_book_columns: u32 => "@flipBookColumns";
        flip_book_frames: u32 => "@flipBookFrames";
        // TextureCoordTranslation
        offset_u: f32 => "@offsetU";
        offset_v: f32 => "@offsetV";
        // RadialProgress
        from_percent: f32 => "@fromPercent";
        to_percent: f32 => "@toPercent";
        // Path
        curve: String => "@curve";
        // Child elements; support depends on the corresponding simulator animation methods.
        origin: OriginXml => "Origin";
        control_points: ControlPointsXml => "ControlPoints";
    }
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct OriginXml {
        point: String => "@point";
        x: f32 => "@x";
        y: f32 => "@y";
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ControlPointsXml {
    #[serde(rename = "ControlPoint", default)]
    pub points: Vec<ControlPointXml>,
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct ControlPointXml {
        name: String => "@name";
        offset_x: f32 => "@offsetX";
        offset_y: f32 => "@offsetY";
    }
}
