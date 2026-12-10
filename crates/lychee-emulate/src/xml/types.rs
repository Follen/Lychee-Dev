// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types.rs, GPL-3.0-only).
//! XML type definitions for WoW UI files.

use serde::Deserialize;

use super::types_animation::{AnimationGroupXml, AnimationXml};
use super::types_elements::{
    ActorXml, ActorsXml, FontStringXml, FramesXml, IncludeXml, LayersXml, ScriptXml, TextureXml,
};
use super::types_fonts::{FontFamilyXml, FontXml};
use super::types_support::{
    AnchorsXml, AnimationsXml, AttributesXml, BackdropXml, BindingXml, ColorXml, FontRefXml,
    InsetsXml, KeyValuesXml, MixinsXml, ModifiedClickXml, ResizeBoundsXml, ScriptsXml,
    ScrollChildXml, SizeXml,
};

/// Root element of a WoW UI XML file.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
#[serde(rename = "Ui")]
pub struct UiXml {
    #[serde(rename = "$value", default)]
    pub elements: Vec<XmlElement>,
}

/// ScopedModifier is a transparent container that wraps child elements.
/// `forbidden` and `fullLockdown` set separate creation-scope states.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct ScopedModifierXml {
    #[serde(
        rename = "@forbidden",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub forbidden: Option<bool>,
    #[serde(
        rename = "@scriptsUseGivenEnv",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub scripts_use_given_env: Option<bool>,
    #[serde(
        rename = "@addToSecureEnv",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub add_to_secure_env: Option<bool>,
    #[serde(
        rename = "@hideFromGlobalEnv",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub hide_from_global_env: Option<bool>,
    #[serde(
        rename = "@fullLockdown",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub full_lockdown: Option<bool>,
    #[serde(
        rename = "@useForbiddenObjectTable",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub use_forbidden_object_table: Option<bool>,
    #[serde(
        rename = "@allowUntaintedCreation",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub allow_untainted_creation: Option<bool>,
    #[serde(rename = "$value", default)]
    pub elements: Vec<XmlElement>,
}

/// XML elements that can appear in a UI definition.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub enum XmlElement {
    // Frame-like widgets
    Frame(FrameXml),
    AuraContainer(FrameXml),
    ManagedAuraContainer(FrameXml),
    Button(FrameXml),
    AuraButton(FrameXml),
    ItemButton(FrameXml),
    CheckButton(FrameXml),
    EditBox(FrameXml),
    ScrollFrame(FrameXml),
    Slider(FrameXml),
    StatusBar(FrameXml),
    GameTooltip(FrameXml),
    ColorSelect(FrameXml),
    Model(FrameXml),
    ModelScene(FrameXml),
    EventFrame(FrameXml),
    CinematicModel(FrameXml),
    PlayerModel(FrameXml),
    DressUpModel(FrameXml),
    Browser(FrameXml),
    Minimap(FrameXml),
    MessageFrame(FrameXml),
    MovieFrame(FrameXml),
    ScrollingMessageFrame(FrameXml),
    SimpleHTML(FrameXml),
    WorldFrame(FrameXml),
    DropDownToggleButton(FrameXml),
    DropdownButton(FrameXml),
    EventButton(FrameXml),
    EventEditBox(FrameXml),
    Cooldown(FrameXml),
    TaxiRouteFrame(FrameXml),
    ModelFFX(FrameXml),
    TabardModel(FrameXml),
    UiCamera(FrameXml),
    UnitPositionFrame(FrameXml),
    OffScreenFrame(FrameXml),
    Checkout(FrameXml),
    FogOfWarFrame(FrameXml),
    QuestPOIFrame(FrameXml),
    ArchaeologyDigSiteFrame(FrameXml),
    ScenarioPOIFrame(FrameXml),
    UIThemeContainerFrame(FrameXml),
    EventScrollFrame(FrameXml),
    ContainedAlertFrame(FrameXml),
    MapScene(FrameXml),
    ScopedModifier(ScopedModifierXml),
    Line(FrameXml),
    // Texture/Font regions
    Texture(TextureXml),
    FontString(FontStringXml),
    // File references (both uppercase and lowercase variants for compatibility)
    Script(ScriptXml),
    #[serde(rename = "script")]
    ScriptLower(ScriptXml),
    Include(IncludeXml),
    #[serde(rename = "include")]
    IncludeLower(IncludeXml),
    // Animation elements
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
    AnimationGroup(AnimationGroupXml),
    // ModelScene elements
    Actor(ActorXml),
    // Font definitions
    Font(FontXml),
    FontFamily(FontFamilyXml),
    // Keybinding/click definitions (no-op, parsed for clean deserialization)
    Binding(BindingXml),
    ModifiedClick(ModifiedClickXml),
    // Text content (from malformed XML or comments)
    #[serde(rename = "$text")]
    Text(String),
    // Unknown elements (intrinsic types, custom elements)
    #[serde(other)]
    Unknown,
}

/// Frame definition in XML.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct FrameXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "@parent", skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(
        rename = "@parentKey",
        alias = "@parentkey",
        skip_serializing_if = "Option::is_none"
    )]
    pub parent_key: Option<String>,
    #[serde(rename = "@inherits", skip_serializing_if = "Option::is_none")]
    pub inherits: Option<String>,
    #[serde(rename = "@mixin", skip_serializing_if = "Option::is_none")]
    pub mixin: Option<String>,
    #[serde(rename = "@secureMixin", skip_serializing_if = "Option::is_none")]
    pub secure_mixin: Option<String>,
    #[serde(rename = "@hidden", skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(rename = "@alpha", skip_serializing_if = "Option::is_none")]
    pub alpha: Option<f32>,
    #[serde(rename = "@scale", skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(rename = "@virtual", skip_serializing_if = "Option::is_none")]
    pub is_virtual: Option<bool>,
    #[serde(rename = "@intrinsic", skip_serializing_if = "Option::is_none")]
    pub intrinsic: Option<bool>,
    #[serde(
        rename = "@propagateMouseInput",
        skip_serializing_if = "Option::is_none"
    )]
    pub propagate_mouse_input: Option<String>,
    #[serde(
        rename = "@propagateMouseInputMask",
        skip_serializing_if = "Option::is_none"
    )]
    pub propagate_mouse_input_mask: Option<String>,
    #[serde(
        rename = "@propagateKeyboardInput",
        skip_serializing_if = "Option::is_none"
    )]
    pub propagate_keyboard_input: Option<bool>,
    #[serde(
        rename = "@propagateHyperlinksToParent",
        skip_serializing_if = "Option::is_none"
    )]
    pub propagate_hyperlinks_to_parent: Option<bool>,
    #[serde(rename = "@setAllPoints", skip_serializing_if = "Option::is_none")]
    pub set_all_points: Option<bool>,
    #[serde(rename = "@clipChildren", skip_serializing_if = "Option::is_none")]
    pub clip_children: Option<bool>,
    #[serde(
        rename = "@resizeToFitContents",
        skip_serializing_if = "Option::is_none"
    )]
    pub resize_to_fit_contents: Option<bool>,
    #[serde(rename = "@enableMouse", skip_serializing_if = "Option::is_none")]
    pub enable_mouse: Option<bool>,
    #[serde(rename = "@enableMouseMotion", skip_serializing_if = "Option::is_none")]
    pub enable_mouse_motion: Option<bool>,
    #[serde(
        rename = "@motionScriptsWhileDisabled",
        skip_serializing_if = "Option::is_none"
    )]
    pub motion_scripts_while_disabled: Option<bool>,
    /// Comma-separated button click registrations observed in Blizzard XML.
    #[serde(rename = "@registerForClicks", skip_serializing_if = "Option::is_none")]
    pub register_for_clicks: Option<String>,
    #[serde(rename = "@enableKeyboard", skip_serializing_if = "Option::is_none")]
    pub enable_keyboard: Option<bool>,
    #[serde(rename = "@clampedToScreen", skip_serializing_if = "Option::is_none")]
    pub clamped_to_screen: Option<bool>,
    /// Button text attribute (localization key or literal text).
    #[serde(rename = "@text", skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(rename = "@parentArray", skip_serializing_if = "Option::is_none")]
    pub parent_array: Option<String>,
    #[serde(rename = "@id", skip_serializing_if = "Option::is_none")]
    pub xml_id: Option<i32>,
    #[serde(rename = "@frameStrata", skip_serializing_if = "Option::is_none")]
    pub frame_strata: Option<String>,
    #[serde(rename = "@frameLevel", skip_serializing_if = "Option::is_none")]
    pub frame_level: Option<i32>,
    #[serde(rename = "@orientation", skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>,
    #[serde(rename = "@rotatesTexture", skip_serializing_if = "Option::is_none")]
    pub rotates_texture: Option<bool>,
    #[serde(rename = "@minValue", skip_serializing_if = "Option::is_none")]
    pub min_value: Option<f64>,
    #[serde(rename = "@maxValue", skip_serializing_if = "Option::is_none")]
    pub max_value: Option<f64>,
    #[serde(rename = "@defaultValue", skip_serializing_if = "Option::is_none")]
    pub default_value: Option<f64>,
    #[serde(rename = "@fixedFrameLevel", skip_serializing_if = "Option::is_none")]
    pub fixed_frame_level: Option<bool>,
    #[serde(rename = "@useParentLevel", skip_serializing_if = "Option::is_none")]
    pub use_parent_level: Option<bool>,
    #[serde(rename = "@toplevel", skip_serializing_if = "Option::is_none")]
    pub toplevel: Option<bool>,
    #[serde(rename = "@protected", skip_serializing_if = "Option::is_none")]
    pub protected: Option<bool>,
    #[serde(rename = "@onUpdateMode", skip_serializing_if = "Option::is_none")]
    pub on_update_mode: Option<String>,
    /// Comma-separated roleset tags (UI.xsd `roleset`).
    #[serde(rename = "@roleset", skip_serializing_if = "Option::is_none")]
    pub roleset: Option<String>,
    /// Host reference for an XML-declared edit box.
    #[serde(
        rename = "@secureReferenceKey",
        skip_serializing_if = "Option::is_none"
    )]
    pub secure_reference_key: Option<String>,
    #[serde(rename = "@multiLine", skip_serializing_if = "Option::is_none")]
    pub multi_line: Option<bool>,
    /// Initial EditBox MaxLetters value from XML.
    #[serde(rename = "@letters", skip_serializing_if = "Option::is_none")]
    pub letters: Option<i32>,
    /// Initial EditBox MaxBytes value from XML.
    #[serde(rename = "@bytes", skip_serializing_if = "Option::is_none")]
    pub bytes: Option<i32>,
    /// Preserve the Wrath string-helper input rather than parsing as an XML bool.
    #[serde(rename = "@password", skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(rename = "@historyLines", skip_serializing_if = "Option::is_none")]
    pub history_lines: Option<i32>,
    #[serde(rename = "@ignoreArrows", skip_serializing_if = "Option::is_none")]
    pub ignore_arrows: Option<bool>,
    #[serde(rename = "@displayDuration", skip_serializing_if = "Option::is_none")]
    pub display_duration: Option<f64>,
    #[serde(rename = "@insertMode", skip_serializing_if = "Option::is_none")]
    pub insert_mode: Option<String>,

    #[serde(skip)]
    pub use_forbidden_object_table: bool,
    #[serde(skip)]
    pub allow_untainted_creation: bool,

    // Child elements collected via $value to allow multiples
    #[serde(rename = "$value", default)]
    pub children: Vec<FrameChildElement>,
}

impl FrameXml {
    /// Get combined mixin string (regular mixin + secureMixin).
    pub fn combined_mixin(&self) -> Option<String> {
        match (&self.mixin, &self.secure_mixin) {
            (Some(m), Some(sm)) => Some(format!("{}, {}", m, sm)),
            (Some(m), None) => Some(m.clone()),
            (None, Some(sm)) => Some(sm.clone()),
            (None, None) => None,
        }
    }

    /// Get the literal `<Mixins>` block if present.
    pub fn mixins(&self) -> Option<&MixinsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::Mixins(m) => Some(m),
            _ => None,
        })
    }

    /// Get the Size element if present.
    pub fn size(&self) -> Option<&SizeXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::Size(s) => Some(s),
            _ => None,
        })
    }

    /// Get the Anchors element if present.
    pub fn anchors(&self) -> Option<&AnchorsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::Anchors(a) => Some(a),
            _ => None,
        })
    }

    /// Get the Scripts element if present.
    pub fn scripts(&self) -> Option<&ScriptsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::Scripts(s) => Some(s),
            _ => None,
        })
    }

    pub fn forbidden_aspects(&self) -> Option<&ForbiddenAspectsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::ForbiddenAspects(aspects) => Some(aspects),
            _ => None,
        })
    }

    /// Get all Layers elements (there can be multiple).
    pub fn layers(&self) -> impl Iterator<Item = &LayersXml> {
        self.children.iter().filter_map(|c| match c {
            FrameChildElement::Layers(l) => Some(l),
            _ => None,
        })
    }

    /// Collect all child frame elements into a Vec of `(frame, tag)` pairs.
    /// Convenience wrapper over `try_for_each_frame_element` for call sites
    /// that want materialised results (primarily tests).
    pub fn all_frame_elements(&self) -> Vec<(&FrameXml, &'static str)> {
        let mut out = Vec::new();
        for child in &self.children {
            collect_frame_child_elements(child, &mut out);
        }
        out
    }

    /// Visit all child frame elements across all `<Frames>` sections and
    /// standalone frame-type children (WoW XML allows frame elements outside
    /// `<Frames>` wrappers).
    pub fn try_for_each_frame_element<E>(
        &self,
        mut visit: impl FnMut(&FrameXml, &'static str) -> Result<(), E>,
    ) -> Result<(), E> {
        for child in &self.children {
            if let FrameChildElement::Frames(frames) = child {
                visit_frames_section(frames, &mut visit)?;
            } else if let Some((frame, tag)) = standalone_frame_child_tag(child) {
                visit(frame, tag)?;
            }
        }
        Ok(())
    }

    /// Get the Attributes element if present.
    pub fn xml_attributes(&self) -> Option<&AttributesXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::Attributes(a) => Some(a),
            _ => None,
        })
    }

    /// Get the first KeyValues element if present.
    pub fn key_values(&self) -> Option<&KeyValuesXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::KeyValues(k) => Some(k),
            _ => None,
        })
    }

    /// Iterate over all KeyValues elements (frames can have multiple `<KeyValues>` blocks).
    pub fn all_key_values(&self) -> impl Iterator<Item = &KeyValuesXml> {
        self.children.iter().filter_map(|c| match c {
            FrameChildElement::KeyValues(k) => Some(k),
            _ => None,
        })
    }

    /// Get the Animations element if present.
    pub fn animations(&self) -> Option<&AnimationsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::Animations(a) => Some(a),
            _ => None,
        })
    }

    pub fn scroll_child(&self) -> Option<&ScrollChildXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::ScrollChild(sc) => Some(sc),
            _ => None,
        })
    }

    /// Get the HitRectInsets element if present.
    pub fn hit_rect_insets(&self) -> Option<&InsetsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::HitRectInsets(i) => Some(i),
            _ => None,
        })
    }

    /// Get the TextInsets element if present.
    pub fn text_insets(&self) -> Option<&InsetsXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::TextInsets(i) => Some(i),
            _ => None,
        })
    }

    /// Get the BarTexture element if present (StatusBar-specific).
    pub fn bar_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::BarTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the NormalTexture element if present (Button-specific).
    pub fn normal_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::NormalTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the PushedTexture element if present (Button-specific).
    pub fn pushed_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::PushedTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the HighlightTexture element if present (Button-specific).
    pub fn highlight_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::HighlightTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the DisabledTexture element if present (Button-specific).
    pub fn disabled_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::DisabledTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the CheckedTexture element if present (CheckButton-specific).
    pub fn checked_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::CheckedTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the DisabledCheckedTexture element if present (CheckButton-specific).
    pub fn disabled_checked_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::DisabledCheckedTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the ThumbTexture element if present (Slider-specific).
    pub fn thumb_texture(&self) -> Option<&TextureXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::ThumbTexture(t) => Some(t),
            _ => None,
        })
    }

    /// Get the ButtonText fontstring if present (Button-specific).
    pub fn button_text(&self) -> Option<&FontStringXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::ButtonText(f) => Some(f),
            _ => None,
        })
    }

    /// Get the FontString child element if present (EditBox-specific).
    pub fn font_string_child(&self) -> Option<&FontStringXml> {
        self.children.iter().find_map(|c| match c {
            FrameChildElement::FontString(f) => Some(f),
            _ => None,
        })
    }

    /// Get font references for button state fonts (NormalFont, HighlightFont, DisabledFont).
    pub fn button_fonts(&self) -> [(&str, Option<&FontRefXml>); 3] {
        let normal = self.children.iter().find_map(|c| match c {
            FrameChildElement::NormalFont(f) => Some(f),
            _ => None,
        });
        let highlight = self.children.iter().find_map(|c| match c {
            FrameChildElement::HighlightFont(f) => Some(f),
            _ => None,
        });
        let disabled = self.children.iter().find_map(|c| match c {
            FrameChildElement::DisabledFont(f) => Some(f),
            _ => None,
        });
        [
            ("SetNormalFontObject", normal),
            ("SetHighlightFontObject", highlight),
            ("SetDisabledFontObject", disabled),
        ]
    }
}

fn visit_frames_section<E>(
    frames: &FramesXml,
    visit: &mut impl FnMut(&FrameXml, &'static str) -> Result<(), E>,
) -> Result<(), E> {
    for element in &frames.elements {
        if let Some((frame, tag)) = element.as_frame_data() {
            visit(frame, tag)?;
        }
    }
    Ok(())
}

fn collect_frame_child_elements<'a>(
    child: &'a FrameChildElement,
    out: &mut Vec<(&'a FrameXml, &'static str)>,
) {
    if let FrameChildElement::Frames(frames) = child {
        collect_frames_section(frames, out);
        return;
    }

    if let Some((frame, tag)) = standalone_frame_child_tag(child) {
        out.push((frame, tag));
    }
}

fn collect_frames_section<'a>(frames: &'a FramesXml, out: &mut Vec<(&'a FrameXml, &'static str)>) {
    for element in &frames.elements {
        if let Some((frame, tag)) = element.as_frame_data() {
            out.push((frame, tag));
        }
    }
}

fn standalone_frame_child_tag(child: &FrameChildElement) -> Option<(&FrameXml, &'static str)> {
    match child {
        FrameChildElement::Frame(f) => Some((f, "Frame")),
        FrameChildElement::Button(f) => Some((f, "Button")),
        FrameChildElement::StatusBar(f) => Some((f, "StatusBar")),
        FrameChildElement::CheckButton(f) => Some((f, "CheckButton")),
        FrameChildElement::EditBox(f) => Some((f, "EditBox")),
        FrameChildElement::ScrollFrame(f) => Some((f, "ScrollFrame")),
        FrameChildElement::Slider(f) => Some((f, "Slider")),
        FrameChildElement::Cooldown(f) => Some((f, "Cooldown")),
        FrameChildElement::GameTooltip(f) => Some((f, "GameTooltip")),
        FrameChildElement::Model(f) => Some((f, "Model")),
        FrameChildElement::ModelScene(f) => Some((f, "ModelScene")),
        FrameChildElement::PlayerModel(f) => Some((f, "PlayerModel")),
        FrameChildElement::MessageFrame(f) => Some((f, "MessageFrame")),
        FrameChildElement::ScrollingMessageFrame(f) => Some((f, "ScrollingMessageFrame")),
        FrameChildElement::SimpleHTML(f) => Some((f, "SimpleHTML")),
        FrameChildElement::ColorSelect(f) => Some((f, "ColorSelect")),
        FrameChildElement::ItemButton(f) => Some((f, "ItemButton")),
        FrameChildElement::EventFrame(f) => Some((f, "EventFrame")),
        _ => None,
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Clone, Default)]
pub struct ForbiddenAspectsXml {
    #[serde(rename = "ForbiddenAspect", default)]
    pub aspects: Vec<ForbiddenAspectXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct ForbiddenAspectXml {
    #[serde(rename = "@aspect")]
    pub aspect: String,
}

/// Child elements that can appear inside a Frame.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
#[serde(rename_all = "PascalCase")]
pub enum FrameChildElement {
    Size(SizeXml),
    Anchors(AnchorsXml),
    Scripts(ScriptsXml),
    Layers(LayersXml),
    Frames(FramesXml),
    KeyValues(KeyValuesXml),
    Mixins(MixinsXml),
    ForbiddenAspects(ForbiddenAspectsXml),
    Attributes(AttributesXml),
    Animations(AnimationsXml),
    NormalTexture(TextureXml),
    PushedTexture(TextureXml),
    DisabledTexture(TextureXml),
    HighlightTexture(TextureXml),
    CheckedTexture(TextureXml),
    DisabledCheckedTexture(TextureXml),
    ButtonText(FontStringXml),
    NormalFont(FontRefXml),
    HighlightFont(FontRefXml),
    DisabledFont(FontRefXml),
    FontString(FontStringXml),
    ScrollChild(ScrollChildXml),
    ThumbTexture(TextureXml),
    BarTexture(TextureXml),
    BarColor(ColorXml),
    Backdrop(BackdropXml),
    ResizeBounds(ResizeBoundsXml),
    HitRectInsets(InsetsXml),
    TextInsets(InsetsXml),
    PushedTextOffset(SizeXml),
    SwipeTexture(TextureXml),
    EdgeTexture(TextureXml),
    BlingTexture(TextureXml),
    ColorWheelTexture(TextureXml),
    ColorWheelThumbTexture(TextureXml),
    ColorValueTexture(TextureXml),
    ColorValueThumbTexture(TextureXml),
    ColorAlphaTexture(TextureXml),
    ColorAlphaThumbTexture(TextureXml),
    FontStringHeader1(FontStringXml),
    FontStringHeader2(FontStringXml),
    FontStringHeader3(FontStringXml),
    NormalColor(ColorXml),
    HighlightColor(ColorXml),
    DisabledColor(ColorXml),
    Actors(ActorsXml),
    FogColor(ColorXml),
    ViewInsets(InsetsXml),
    Frame(FrameXml),
    Button(FrameXml),
    StatusBar(FrameXml),
    CheckButton(FrameXml),
    EditBox(FrameXml),
    ScrollFrame(FrameXml),
    Slider(FrameXml),
    Cooldown(FrameXml),
    GameTooltip(FrameXml),
    Model(FrameXml),
    ModelScene(FrameXml),
    PlayerModel(FrameXml),
    MessageFrame(FrameXml),
    ScrollingMessageFrame(FrameXml),
    SimpleHTML(FrameXml),
    ColorSelect(FrameXml),
    ItemButton(FrameXml),
    EventFrame(FrameXml),
    #[serde(other)]
    Unknown,
}
