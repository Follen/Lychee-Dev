// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_support.rs, GPL-3.0-only).
use serde::Deserialize;

use super::types_animation::AnimationGroupXml;
use super::types_elements::FrameElement;

/// Animations container.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct AnimationsXml {
    #[serde(rename = "$value", default)]
    pub animations: Vec<AnimationGroupXml>,
}

/// Literal frame mixin list (`<Mixins><Mixin key="..."/></Mixins>`).
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct MixinsXml {
    #[serde(rename = "Mixin", default)]
    pub entries: Vec<MixinXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct MixinXml {
    #[serde(rename = "@key")]
    pub key: String,
    #[serde(rename = "@source", skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(rename = "@targetPartition", skip_serializing_if = "Option::is_none")]
    pub target_partition: Option<String>,
    #[serde(rename = "@inboundPartition", skip_serializing_if = "Option::is_none")]
    pub inbound_partition: Option<String>,
    #[serde(rename = "@secureDelegates", skip_serializing_if = "Option::is_none")]
    pub secure_delegates: Option<bool>,
}

/// Font reference (for NormalFont, HighlightFont, etc.)
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct FontRefXml {
    #[serde(rename = "@style", skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(rename = "@inherits", skip_serializing_if = "Option::is_none")]
    pub inherits: Option<String>,
}

/// ScrollChild element.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ScrollChildXml {
    #[serde(rename = "$value", default)]
    pub children: Vec<FrameElement>,
}

xml_options! {
    /// Backdrop element (legacy).
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct BackdropXml {
        bg_file: String => "@bgFile";
        edge_file: String => "@edgeFile";
        tile: bool => "@tile";
    }
}

xml_options! {
    /// ResizeBounds element.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct ResizeBoundsXml {
        min_width: f32 => "@minWidth";
        min_height: f32 => "@minHeight";
        max_width: f32 => "@maxWidth";
        max_height: f32 => "@maxHeight";
    }
}

xml_options! {
    /// Insets element.
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct InsetsXml {
        left: f32 => "@left";
        right: f32 => "@right";
        top: f32 => "@top";
        bottom: f32 => "@bottom";
        abs_inset: AbsInsetXml => "AbsInset";
    }
}

impl InsetsXml {
    pub fn left(&self) -> f32 {
        self.left
            .or_else(|| self.abs_inset.as_ref()?.left)
            .unwrap_or(0.0)
    }

    pub fn right(&self) -> f32 {
        self.right
            .or_else(|| self.abs_inset.as_ref()?.right)
            .unwrap_or(0.0)
    }

    pub fn top(&self) -> f32 {
        self.top
            .or_else(|| self.abs_inset.as_ref()?.top)
            .unwrap_or(0.0)
    }

    pub fn bottom(&self) -> f32 {
        self.bottom
            .or_else(|| self.abs_inset.as_ref()?.bottom)
            .unwrap_or(0.0)
    }
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct AbsInsetXml {
        left: f32 => "@left";
        right: f32 => "@right";
        top: f32 => "@top";
        bottom: f32 => "@bottom";
    }
}

xml_options! {
    /// Size definition.
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct SizeXml {
        x: f32 => "@x";
        y: f32 => "@y";
        abs_dimension: AbsDimensionXml => "AbsDimension";
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct AbsDimensionXml {
    #[serde(rename = "@x", skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(rename = "@y", skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
}

/// Anchors container.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct AnchorsXml {
    #[serde(rename = "Anchor", default)]
    pub anchors: Vec<AnchorXml>,
}

xml_options! {
    /// Single anchor definition.
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct AnchorXml {
        point: String => "@point";
        relative_to: String => "@relativeTo";
        /// Relative key like "$parent.ScrollBox" or "$parent.Performance"
        relative_key: String => "@relativeKey";
        relative_point: String => "@relativePoint";
        x: f32 => "@x";
        y: f32 => "@y";
        offset: OffsetXml => "Offset";
    }
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct OffsetXml {
        x: f32 => "@x";
        y: f32 => "@y";
        abs_dimension: AbsDimensionXml => "AbsDimension";
    }
}

// Preserve both the serialized field order and the binding order. Click hooks
// bind immediately after OnLoad, before the ordinary event handlers.
macro_rules! script_handlers {
    ($($field:ident => $event:literal),+ $(,)?) => {
        #[derive(Debug, serde::Serialize, Deserialize, Clone, Default)]
        pub struct ScriptsXml {
            #[serde(rename = "OnLoad", default)]
            pub on_load: Vec<ScriptBodyXml>,
            $(#[serde(rename = $event, default)]
            pub $field: Vec<ScriptBodyXml>,)+
            #[serde(rename = "PreClick", default)]
            pub pre_click: Vec<ScriptBodyXml>,
            #[serde(rename = "PostClick", default)]
            pub post_click: Vec<ScriptBodyXml>,
        }

        impl ScriptsXml {
            pub(crate) fn handlers(&self) -> impl Iterator<Item = (&'static str, &[ScriptBodyXml])> {
                [
                    ("OnLoad", self.on_load.as_slice()),
                    ("PreClick", &self.pre_click),
                    ("PostClick", &self.post_click),
                    $(($event, &self.$field),)+
                ].into_iter()
            }
        }
    };
}

script_handlers! {
    on_event => "OnEvent",
    on_update => "OnUpdate",
    on_movie_finished => "OnMovieFinished",
    on_click => "OnClick",
    on_double_click => "OnDoubleClick",
    on_show => "OnShow",
    on_hide => "OnHide",
    on_enter => "OnEnter",
    on_leave => "OnLeave",
    on_mouse_down => "OnMouseDown",
    on_mouse_up => "OnMouseUp",
    on_mouse_wheel => "OnMouseWheel",
    on_ui_map_changed => "OnUiMapChanged",
    on_drag_start => "OnDragStart",
    on_drag_stop => "OnDragStop",
    on_receive_drag => "OnReceiveDrag",
    on_enter_pressed => "OnEnterPressed",
    on_escape_pressed => "OnEscapePressed",
    on_tab_pressed => "OnTabPressed",
    on_space_pressed => "OnSpacePressed",
    on_arrow_pressed => "OnArrowPressed",
    on_cursor_changed => "OnCursorChanged",
    on_text_changed => "OnTextChanged",
    on_text_set => "OnTextSet",
    on_char => "OnChar",
    on_edit_focus_gained => "OnEditFocusGained",
    on_edit_focus_lost => "OnEditFocusLost",
    on_input_language_changed => "OnInputLanguageChanged",
    on_key_down => "OnKeyDown",
    on_key_up => "OnKeyUp",
    on_game_pad_stick => "OnGamePadStick",
    on_value_changed => "OnValueChanged",
    on_horizontal_scroll => "OnHorizontalScroll",
    on_vertical_scroll => "OnVerticalScroll",
    on_scroll_range_changed => "OnScrollRangeChanged",
    on_enable => "OnEnable",
    on_disable => "OnDisable",
    on_size_changed => "OnSizeChanged",
    on_attribute_changed => "OnAttributeChanged",
    on_hyperlink_click => "OnHyperlinkClick",
    on_hyperlink_enter => "OnHyperlinkEnter",
    on_hyperlink_leave => "OnHyperlinkLeave",
    on_play => "OnPlay",
    on_finished => "OnFinished",
    on_stop => "OnStop",
    on_loop => "OnLoop",
    on_pause => "OnPause",
    on_tooltip_cleared => "OnTooltipCleared",
    on_tooltip_add_money => "OnTooltipAddMoney",
    on_tooltip_set_default_anchor => "OnTooltipSetDefaultAnchor",
    on_tooltip_set_framestack => "OnTooltipSetFramestack",
    on_tooltip_set_quest => "OnTooltipSetQuest",
    on_tooltip_set_spell => "OnTooltipSetSpell",
    on_tooltip_set_item => "OnTooltipSetItem",
    on_tooltip_set_unit => "OnTooltipSetUnit",
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Clone, Default)]
    pub struct ScriptBodyXml {
        body: String => "$text";
        function: String => "@function";
        method: String => "@method";
        inherit: String => "@inherit";
        intrinsic_order: String => "@intrinsicOrder";
        auto_enable_input: bool => "@autoEnableInput";
    }
}

/// Attributes container for frame attributes set via XML.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct AttributesXml {
    #[serde(rename = "Attribute", default)]
    pub entries: Vec<AttributeXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct AttributeXml {
    #[serde(rename = "@name")]
    pub name: String,
    #[serde(rename = "@type", skip_serializing_if = "Option::is_none")]
    pub attr_type: Option<String>,
    #[serde(rename = "@value", skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// KeyValues container for custom properties.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct KeyValuesXml {
    #[serde(rename = "KeyValue", default)]
    pub values: Vec<KeyValueXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct KeyValueXml {
    #[serde(rename = "@key")]
    pub key: String,
    #[serde(rename = "@value", default)]
    pub value: String,
    #[serde(rename = "@type", skip_serializing_if = "Option::is_none")]
    pub value_type: Option<String>,
    #[serde(rename = "@source", skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct ColorXml {
        r: f32 => "@r";
        g: f32 => "@g";
        b: f32 => "@b";
        a: f32 => "@a";
        color: String => "@color";
    }
}

xml_options! {
    #[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
    pub struct BindingXml {
        name: String => "@name";
        category: String => "@category";
        header: String => "@header";
        @fields {
            #[serde(rename = "@runOnUp", default)]
            pub run_on_up: bool,
            #[serde(rename = "$text", skip_serializing_if = "Option::is_none")]
            pub body: Option<String>,
            #[serde(skip, skip_serializing_if = "Option::is_none")]
            pub source_path: Option<std::path::PathBuf>,
            #[serde(skip)]
            pub source_line: usize,
        }
    }
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ModifiedClickXml {
    #[serde(rename = "@action", skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(rename = "@default", skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

xml_options! {
    /// `<Gradient orientation="VERTICAL"><MinColor .../><MaxColor .../></Gradient>`
    #[derive(Debug, serde::Serialize, Deserialize, Clone)]
    pub struct GradientXml {
        orientation: String => "@orientation";
        min_color: ColorXml => "MinColor";
        max_color: ColorXml => "MaxColor";
    }
}
