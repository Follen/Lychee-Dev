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

/// Backdrop element (legacy).
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct BackdropXml {
    #[serde(rename = "@bgFile", skip_serializing_if = "Option::is_none")]
    pub bg_file: Option<String>,
    #[serde(rename = "@edgeFile", skip_serializing_if = "Option::is_none")]
    pub edge_file: Option<String>,
    #[serde(rename = "@tile", skip_serializing_if = "Option::is_none")]
    pub tile: Option<bool>,
}

/// ResizeBounds element.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ResizeBoundsXml {
    #[serde(rename = "@minWidth", skip_serializing_if = "Option::is_none")]
    pub min_width: Option<f32>,
    #[serde(rename = "@minHeight", skip_serializing_if = "Option::is_none")]
    pub min_height: Option<f32>,
    #[serde(rename = "@maxWidth", skip_serializing_if = "Option::is_none")]
    pub max_width: Option<f32>,
    #[serde(rename = "@maxHeight", skip_serializing_if = "Option::is_none")]
    pub max_height: Option<f32>,
}

/// Insets element.
#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct InsetsXml {
    #[serde(rename = "@left", skip_serializing_if = "Option::is_none")]
    pub left: Option<f32>,
    #[serde(rename = "@right", skip_serializing_if = "Option::is_none")]
    pub right: Option<f32>,
    #[serde(rename = "@top", skip_serializing_if = "Option::is_none")]
    pub top: Option<f32>,
    #[serde(rename = "@bottom", skip_serializing_if = "Option::is_none")]
    pub bottom: Option<f32>,
    #[serde(rename = "AbsInset", skip_serializing_if = "Option::is_none")]
    pub abs_inset: Option<AbsInsetXml>,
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

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct AbsInsetXml {
    #[serde(rename = "@left", skip_serializing_if = "Option::is_none")]
    pub left: Option<f32>,
    #[serde(rename = "@right", skip_serializing_if = "Option::is_none")]
    pub right: Option<f32>,
    #[serde(rename = "@top", skip_serializing_if = "Option::is_none")]
    pub top: Option<f32>,
    #[serde(rename = "@bottom", skip_serializing_if = "Option::is_none")]
    pub bottom: Option<f32>,
}

/// Size definition.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct SizeXml {
    #[serde(rename = "@x", skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(rename = "@y", skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(rename = "AbsDimension", skip_serializing_if = "Option::is_none")]
    pub abs_dimension: Option<AbsDimensionXml>,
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

/// Single anchor definition.
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct AnchorXml {
    #[serde(rename = "@point", skip_serializing_if = "Option::is_none")]
    pub point: Option<String>,
    #[serde(rename = "@relativeTo", skip_serializing_if = "Option::is_none")]
    pub relative_to: Option<String>,
    /// Relative key like "$parent.ScrollBox" or "$parent.Performance"
    #[serde(rename = "@relativeKey", skip_serializing_if = "Option::is_none")]
    pub relative_key: Option<String>,
    #[serde(rename = "@relativePoint", skip_serializing_if = "Option::is_none")]
    pub relative_point: Option<String>,
    #[serde(rename = "@x", skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(rename = "@y", skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(rename = "Offset", skip_serializing_if = "Option::is_none")]
    pub offset: Option<OffsetXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct OffsetXml {
    #[serde(rename = "@x", skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(rename = "@y", skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(rename = "AbsDimension", skip_serializing_if = "Option::is_none")]
    pub abs_dimension: Option<AbsDimensionXml>,
}

/// Scripts container.
#[derive(Debug, serde::Serialize, Deserialize, Clone, Default)]
pub struct ScriptsXml {
    #[serde(rename = "OnLoad", default)]
    pub on_load: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEvent", default)]
    pub on_event: Vec<ScriptBodyXml>,
    #[serde(rename = "OnUpdate", default)]
    pub on_update: Vec<ScriptBodyXml>,
    #[serde(rename = "OnMovieFinished", default)]
    pub on_movie_finished: Vec<ScriptBodyXml>,
    #[serde(rename = "OnClick", default)]
    pub on_click: Vec<ScriptBodyXml>,
    #[serde(rename = "OnDoubleClick", default)]
    pub on_double_click: Vec<ScriptBodyXml>,
    #[serde(rename = "OnShow", default)]
    pub on_show: Vec<ScriptBodyXml>,
    #[serde(rename = "OnHide", default)]
    pub on_hide: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEnter", default)]
    pub on_enter: Vec<ScriptBodyXml>,
    #[serde(rename = "OnLeave", default)]
    pub on_leave: Vec<ScriptBodyXml>,
    #[serde(rename = "OnMouseDown", default)]
    pub on_mouse_down: Vec<ScriptBodyXml>,
    #[serde(rename = "OnMouseUp", default)]
    pub on_mouse_up: Vec<ScriptBodyXml>,
    #[serde(rename = "OnMouseWheel", default)]
    pub on_mouse_wheel: Vec<ScriptBodyXml>,
    #[serde(rename = "OnUiMapChanged", default)]
    pub on_ui_map_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnDragStart", default)]
    pub on_drag_start: Vec<ScriptBodyXml>,
    #[serde(rename = "OnDragStop", default)]
    pub on_drag_stop: Vec<ScriptBodyXml>,
    #[serde(rename = "OnReceiveDrag", default)]
    pub on_receive_drag: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEnterPressed", default)]
    pub on_enter_pressed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEscapePressed", default)]
    pub on_escape_pressed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTabPressed", default)]
    pub on_tab_pressed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnSpacePressed", default)]
    pub on_space_pressed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnArrowPressed", default)]
    pub on_arrow_pressed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnCursorChanged", default)]
    pub on_cursor_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTextChanged", default)]
    pub on_text_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTextSet", default)]
    pub on_text_set: Vec<ScriptBodyXml>,
    #[serde(rename = "OnChar", default)]
    pub on_char: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEditFocusGained", default)]
    pub on_edit_focus_gained: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEditFocusLost", default)]
    pub on_edit_focus_lost: Vec<ScriptBodyXml>,
    #[serde(rename = "OnInputLanguageChanged", default)]
    pub on_input_language_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnKeyDown", default)]
    pub on_key_down: Vec<ScriptBodyXml>,
    #[serde(rename = "OnKeyUp", default)]
    pub on_key_up: Vec<ScriptBodyXml>,
    #[serde(rename = "OnGamePadStick", default)]
    pub on_game_pad_stick: Vec<ScriptBodyXml>,
    #[serde(rename = "OnValueChanged", default)]
    pub on_value_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnHorizontalScroll", default)]
    pub on_horizontal_scroll: Vec<ScriptBodyXml>,
    #[serde(rename = "OnVerticalScroll", default)]
    pub on_vertical_scroll: Vec<ScriptBodyXml>,
    #[serde(rename = "OnScrollRangeChanged", default)]
    pub on_scroll_range_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnEnable", default)]
    pub on_enable: Vec<ScriptBodyXml>,
    #[serde(rename = "OnDisable", default)]
    pub on_disable: Vec<ScriptBodyXml>,
    #[serde(rename = "OnSizeChanged", default)]
    pub on_size_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnAttributeChanged", default)]
    pub on_attribute_changed: Vec<ScriptBodyXml>,
    #[serde(rename = "OnHyperlinkClick", default)]
    pub on_hyperlink_click: Vec<ScriptBodyXml>,
    #[serde(rename = "OnHyperlinkEnter", default)]
    pub on_hyperlink_enter: Vec<ScriptBodyXml>,
    #[serde(rename = "OnHyperlinkLeave", default)]
    pub on_hyperlink_leave: Vec<ScriptBodyXml>,
    #[serde(rename = "OnPlay", default)]
    pub on_play: Vec<ScriptBodyXml>,
    #[serde(rename = "OnFinished", default)]
    pub on_finished: Vec<ScriptBodyXml>,
    #[serde(rename = "OnStop", default)]
    pub on_stop: Vec<ScriptBodyXml>,
    #[serde(rename = "OnLoop", default)]
    pub on_loop: Vec<ScriptBodyXml>,
    #[serde(rename = "OnPause", default)]
    pub on_pause: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipCleared", default)]
    pub on_tooltip_cleared: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipAddMoney", default)]
    pub on_tooltip_add_money: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipSetDefaultAnchor", default)]
    pub on_tooltip_set_default_anchor: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipSetFramestack", default)]
    pub on_tooltip_set_framestack: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipSetQuest", default)]
    pub on_tooltip_set_quest: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipSetSpell", default)]
    pub on_tooltip_set_spell: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipSetItem", default)]
    pub on_tooltip_set_item: Vec<ScriptBodyXml>,
    #[serde(rename = "OnTooltipSetUnit", default)]
    pub on_tooltip_set_unit: Vec<ScriptBodyXml>,
    #[serde(rename = "PreClick", default)]
    pub pre_click: Vec<ScriptBodyXml>,
    #[serde(rename = "PostClick", default)]
    pub post_click: Vec<ScriptBodyXml>,
}

#[derive(Debug, serde::Serialize, Deserialize, Clone, Default)]
pub struct ScriptBodyXml {
    #[serde(rename = "$text", skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(rename = "@function", skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(rename = "@method", skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(rename = "@inherit", skip_serializing_if = "Option::is_none")]
    pub inherit: Option<String>,
    #[serde(rename = "@intrinsicOrder", skip_serializing_if = "Option::is_none")]
    pub intrinsic_order: Option<String>,
    #[serde(rename = "@autoEnableInput", skip_serializing_if = "Option::is_none")]
    pub auto_enable_input: Option<bool>,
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

#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct ColorXml {
    #[serde(rename = "@r", skip_serializing_if = "Option::is_none")]
    pub r: Option<f32>,
    #[serde(rename = "@g", skip_serializing_if = "Option::is_none")]
    pub g: Option<f32>,
    #[serde(rename = "@b", skip_serializing_if = "Option::is_none")]
    pub b: Option<f32>,
    #[serde(rename = "@a", skip_serializing_if = "Option::is_none")]
    pub a: Option<f32>,
    #[serde(rename = "@color", skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct BindingXml {
    #[serde(rename = "@name", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "@category", skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(rename = "@header", skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(rename = "@runOnUp", default)]
    pub run_on_up: bool,
    #[serde(rename = "$text", skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<std::path::PathBuf>,
    #[serde(skip)]
    pub source_line: usize,
}

#[derive(Debug, serde::Serialize, Deserialize, Default, Clone)]
pub struct ModifiedClickXml {
    #[serde(rename = "@action", skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(rename = "@default", skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// `<Gradient orientation="VERTICAL"><MinColor .../><MaxColor .../></Gradient>`
#[derive(Debug, serde::Serialize, Deserialize, Clone)]
pub struct GradientXml {
    #[serde(rename = "@orientation", skip_serializing_if = "Option::is_none")]
    pub orientation: Option<String>,
    #[serde(rename = "MinColor", skip_serializing_if = "Option::is_none")]
    pub min_color: Option<ColorXml>,
    #[serde(rename = "MaxColor", skip_serializing_if = "Option::is_none")]
    pub max_color: Option<ColorXml>,
}
