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

xml_options! {
    /// ScopedModifier is a transparent container that wraps child elements.
    /// `forbidden` and `fullLockdown` set separate creation-scope states.
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct ScopedModifierXml {
        forbidden: bool => "@forbidden", default;
        scripts_use_given_env: bool => "@scriptsUseGivenEnv", default;
        add_to_secure_env: bool => "@addToSecureEnv", default;
        hide_from_global_env: bool => "@hideFromGlobalEnv", default;
        full_lockdown: bool => "@fullLockdown", default;
        use_forbidden_object_table: bool => "@useForbiddenObjectTable", default;
        allow_untainted_creation: bool => "@allowUntaintedCreation", default;
        @fields {
            #[serde(rename = "$value", default)]
            pub elements: Vec<XmlElement>,
        }
    }
}

frame_elements! {
    /// XML elements that can appear in a UI definition.
    XmlElement {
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
}

xml_options! {
    /// Frame definition in XML.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct FrameXml {
        name: String => "@name";
        parent: String => "@parent";
        parent_key: String => "@parentKey", alias = "@parentkey";
        inherits: String => "@inherits";
        mixin: String => "@mixin";
        secure_mixin: String => "@secureMixin";
        hidden: bool => "@hidden";
        alpha: f32 => "@alpha";
        scale: f32 => "@scale";
        is_virtual: bool => "@virtual";
        intrinsic: bool => "@intrinsic";
        propagate_mouse_input: String => "@propagateMouseInput";
        propagate_mouse_input_mask: String => "@propagateMouseInputMask";
        propagate_keyboard_input: bool => "@propagateKeyboardInput";
        propagate_hyperlinks_to_parent: bool => "@propagateHyperlinksToParent";
        set_all_points: bool => "@setAllPoints";
        clip_children: bool => "@clipChildren";
        resize_to_fit_contents: bool => "@resizeToFitContents";
        enable_mouse: bool => "@enableMouse";
        enable_mouse_motion: bool => "@enableMouseMotion";
        motion_scripts_while_disabled: bool => "@motionScriptsWhileDisabled";
        /// Comma-separated button click registrations observed in Blizzard XML.
        register_for_clicks: String => "@registerForClicks";
        enable_keyboard: bool => "@enableKeyboard";
        clamped_to_screen: bool => "@clampedToScreen";
        /// Button text attribute (localization key or literal text).
        text: String => "@text";
        parent_array: String => "@parentArray";
        xml_id: i32 => "@id";
        frame_strata: String => "@frameStrata";
        frame_level: i32 => "@frameLevel";
        orientation: String => "@orientation";
        rotates_texture: bool => "@rotatesTexture";
        min_value: f64 => "@minValue";
        max_value: f64 => "@maxValue";
        default_value: f64 => "@defaultValue";
        fixed_frame_level: bool => "@fixedFrameLevel";
        use_parent_level: bool => "@useParentLevel";
        toplevel: bool => "@toplevel";
        protected: bool => "@protected";
        on_update_mode: String => "@onUpdateMode";
        /// Comma-separated roleset tags (UI.xsd `roleset`).
        roleset: String => "@roleset";
        /// Host reference for an XML-declared edit box.
        secure_reference_key: String => "@secureReferenceKey";
        multi_line: bool => "@multiLine";
        /// Initial EditBox MaxLetters value from XML.
        letters: i32 => "@letters";
        /// Initial EditBox MaxBytes value from XML.
        bytes: i32 => "@bytes";
        /// Preserve the Wrath string-helper input rather than parsing as an XML bool.
        password: String => "@password";
        history_lines: i32 => "@historyLines";
        ignore_arrows: bool => "@ignoreArrows";
        display_duration: f64 => "@displayDuration";
        insert_mode: String => "@insertMode";
        @fields {
            #[serde(skip)]
            pub use_forbidden_object_table: bool,
            #[serde(skip)]
            pub allow_untainted_creation: bool,

            // Child elements collected via $value to allow multiples
            #[serde(rename = "$value", default)]
            pub children: Vec<FrameChildElement>,
        }
    }
}

macro_rules! frame_children {
    ($($method:ident => $variant:ident($ty:ty)),+ $(,)?) => {$(
        pub fn $method(&self) -> Option<&$ty> {
            self.children.iter().find_map(|child| match child {
                FrameChildElement::$variant(value) => Some(value),
                _ => None,
            })
        }
    )+};
}

impl FrameXml {
    frame_children! {
        mixins => Mixins(MixinsXml),
        size => Size(SizeXml),
        anchors => Anchors(AnchorsXml),
        scripts => Scripts(ScriptsXml),
        forbidden_aspects => ForbiddenAspects(ForbiddenAspectsXml),
        xml_attributes => Attributes(AttributesXml),
        key_values => KeyValues(KeyValuesXml),
        animations => Animations(AnimationsXml),
        scroll_child => ScrollChild(ScrollChildXml),
        hit_rect_insets => HitRectInsets(InsetsXml),
        text_insets => TextInsets(InsetsXml),
        bar_texture => BarTexture(TextureXml),
        normal_texture => NormalTexture(TextureXml),
        pushed_texture => PushedTexture(TextureXml),
        highlight_texture => HighlightTexture(TextureXml),
        disabled_texture => DisabledTexture(TextureXml),
        checked_texture => CheckedTexture(TextureXml),
        disabled_checked_texture => DisabledCheckedTexture(TextureXml),
        thumb_texture => ThumbTexture(TextureXml),
        button_text => ButtonText(FontStringXml),
        font_string_child => FontString(FontStringXml),
    }

    /// Get combined mixin string (regular mixin + secureMixin).
    pub fn combined_mixin(&self) -> Option<String> {
        match (&self.mixin, &self.secure_mixin) {
            (Some(m), Some(sm)) => Some(format!("{}, {}", m, sm)),
            (Some(m), None) => Some(m.clone()),
            (None, Some(sm)) => Some(sm.clone()),
            (None, None) => None,
        }
    }

    /// Get all Layers elements (there can be multiple).
    pub fn layers(&self) -> impl Iterator<Item = &LayersXml> {
        self.children.iter().filter_map(|c| match c {
            FrameChildElement::Layers(l) => Some(l),
            _ => None,
        })
    }

    /// Collect all child frame elements into a Vec of `(frame, tag)` pairs.
    pub fn all_frame_elements(&self) -> Vec<(&FrameXml, &'static str)> {
        self.frame_elements().collect()
    }

    /// Visit all child frame elements across all `<Frames>` sections and
    /// standalone frame-type children (WoW XML allows frame elements outside
    /// `<Frames>` wrappers).
    pub fn try_for_each_frame_element<E>(
        &self,
        mut visit: impl FnMut(&FrameXml, &'static str) -> Result<(), E>,
    ) -> Result<(), E> {
        self.frame_elements()
            .try_for_each(|(frame, tag)| visit(frame, tag))
    }

    fn frame_elements(&self) -> impl Iterator<Item = (&FrameXml, &'static str)> {
        self.children.iter().flat_map(|child| {
            let nested = match child {
                FrameChildElement::Frames(frames) => frames.elements.as_slice(),
                _ => &[],
            };
            standalone_frame_child_tag(child)
                .into_iter()
                .chain(nested.iter().filter_map(super::FrameElement::as_frame_data))
        })
    }

    /// Iterate over all KeyValues elements (frames can have multiple `<KeyValues>` blocks).
    pub fn all_key_values(&self) -> impl Iterator<Item = &KeyValuesXml> {
        self.children.iter().filter_map(|c| match c {
            FrameChildElement::KeyValues(k) => Some(k),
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
