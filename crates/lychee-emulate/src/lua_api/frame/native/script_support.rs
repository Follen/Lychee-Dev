// Adapted from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (src/lua_api/frame/methods/text_attribute_event/events.rs, GPL-3.0-only).
use super::*;
use crate::widget::WidgetType;
pub(super) fn has_script(s: &mut LuaState) -> LuaResult<u32> {
    let id = frame_id(s, 1)?;
    let handler = String::from_stack(s, 2)?;
    let h = borrow_state(s)?;
    let widget = h
        .widgets
        .get(id)
        .ok_or_else(|| runtime_error("unknown widget"))?;
    let kind = widget.widget_type;
    let obj = widget.object_type_name.as_deref();
    let family = h.profile.source_family;
    if kind == WidgetType::EditBox
        && handler == "OnArrowPressed"
        && family == crate::SourceFamily::WrathTitan
    {
        drop(h);
        return Val::Nil.into_stack(s);
    }
    let supported = if obj.is_some_and(is_animation_group_object_type) {
        is_animation_group_script_handler(&handler)
    } else if obj.is_some_and(is_animation_object_type) {
        is_animation_script_handler(&handler)
    } else {
        (family == crate::SourceFamily::Mists
            && obj == Some("MovieFrame")
            && handler == "OnMovieFinished")
            || is_widget_agnostic_script_handler(&handler)
            || is_widget_specific_script_handler(kind, obj, &handler, family)
    };
    drop(h);
    supported.into_stack(s)
}
fn is_animation_group_object_type(object_type_name: &str) -> bool {
    object_type_name == "AnimationGroup"
}

fn is_animation_object_type(object_type_name: &str) -> bool {
    matches!(
        object_type_name,
        "Alpha"
            | "Rotation"
            | "TextureCoordTranslation"
            | "Translation"
            | "Scale"
            | "LineTranslation"
            | "LineScale"
            | "Path"
            | "FlipBook"
            | "VertexColor"
            | "RadialProgress"
            | "Animation"
    )
}

/// Handlers supported on every Animation subtype (Alpha, Translation, ...).
/// Matches real-client ground truth captured by `docs/addons/AnimScriptProbe`.
fn is_animation_script_handler(handler_name: &str) -> bool {
    matches!(
        handler_name,
        "OnLoad" | "OnUpdate" | "OnPlay" | "OnPause" | "OnStop" | "OnFinished"
    )
}

/// AnimationGroup supports the Animation handler set plus OnLoop.
fn is_animation_group_script_handler(handler_name: &str) -> bool {
    is_animation_script_handler(handler_name) || handler_name == "OnLoop"
}

fn is_widget_agnostic_script_handler(handler_name: &str) -> bool {
    is_common_script_handler(handler_name)
        || is_keyboard_script_handler(handler_name)
        || is_hyperlink_script_handler(handler_name)
}

fn is_widget_specific_script_handler(
    widget_type: WidgetType,
    object_type_name: Option<&str>,
    handler_name: &str,
    family: crate::SourceFamily,
) -> bool {
    match handler_name {
        "OnGamePadButtonDown" | "OnGamePadButtonUp" => {
            supports_gamepad_button_script(widget_type, family)
        }
        "OnClick" | "PreClick" | "PostClick" => {
            matches!(widget_type, WidgetType::Button | WidgetType::CheckButton)
        }
        "OnDoubleClick" => true,
        "OnEnable" | "OnDisable" => supports_enable_disable_script(widget_type),
        "OnArrowPressed" => {
            widget_type == WidgetType::EditBox && family != crate::SourceFamily::WrathTitan
        }
        "OnTextChanged"
        | "OnTextSet"
        | "OnEditFocusGained"
        | "OnEditFocusLost"
        | "OnInputLanguageChanged"
        | "OnCursorChanged" => widget_type == WidgetType::EditBox,
        "OnCooldownDone" => matches!(widget_type, WidgetType::Cooldown),
        "OnValueChanged" => matches!(widget_type, WidgetType::Slider | WidgetType::StatusBar),
        "OnMinMaxChanged" => widget_type == WidgetType::Slider,
        "OnVerticalScroll" | "OnHorizontalScroll" | "OnScrollRangeChanged" => {
            matches!(widget_type, WidgetType::ScrollFrame | WidgetType::EditBox)
        }
        "OnColorSelect" => matches!(widget_type, WidgetType::ColorSelect),
        "OnTooltipCleared"
        | "OnTooltipAddMoney"
        | "OnTooltipSetDefaultAnchor"
        | "OnTooltipSetFrameStack"
        | "OnTooltipSetQuest"
        | "OnTooltipSetSpell"
        | "OnTooltipSetItem"
        | "OnTooltipSetUnit"
        | "OnTooltipSetFramestack" => widget_type == WidgetType::GameTooltip,
        "OnModelLoaded" | "OnModelCleared" | "OnDressModel" => {
            supports_model_script_handler(widget_type, object_type_name)
        }
        _ => false,
    }
}

fn supports_gamepad_button_script(kind: WidgetType, family: crate::SourceFamily) -> bool {
    family != crate::SourceFamily::WrathTitan
        && matches!(kind, WidgetType::Frame | WidgetType::Button)
}

fn supports_model_script_handler(widget_type: WidgetType, object_type_name: Option<&str>) -> bool {
    matches!(
        widget_type,
        WidgetType::Model | WidgetType::ModelScene | WidgetType::PlayerModel
    ) || object_type_name == Some("ModelSceneActor")
}

fn supports_enable_disable_script(widget_type: WidgetType) -> bool {
    matches!(
        widget_type,
        WidgetType::Frame
            | WidgetType::Button
            | WidgetType::CheckButton
            | WidgetType::EditBox
            | WidgetType::Slider
            | WidgetType::ScrollFrame
    )
}

fn is_common_script_handler(handler_name: &str) -> bool {
    // NOTE: the animation handlers (OnPlay/OnPause/OnStop/OnFinished/OnLoop) are
    // intentionally NOT here. They are gated per animation type in
    // `script_supported_for_widget`; the live client rejects them on
    // non-animation widgets such as Frame.
    matches!(
        handler_name,
        "OnLoad"
            | "OnEvent"
            | "OnUpdate"
            | "OnShow"
            | "OnHide"
            | "OnEnter"
            | "OnLeave"
            | "OnMouseDown"
            | "OnMouseUp"
            | "OnMouseWheel"
            | "OnDragStart"
            | "OnDragStop"
            | "OnReceiveDrag"
            | "OnSizeChanged"
            | "OnAttributeChanged"
    )
}

fn is_keyboard_script_handler(handler_name: &str) -> bool {
    matches!(
        handler_name,
        "OnEnterPressed"
            | "OnEscapePressed"
            | "OnTabPressed"
            | "OnSpacePressed"
            | "OnChar"
            | "OnKeyDown"
            | "OnKeyUp"
            | "OnGamePadStick"
            | "OnGamepadStick"
    )
}

fn is_hyperlink_script_handler(handler_name: &str) -> bool {
    matches!(
        handler_name,
        "OnHyperlinkClick" | "OnHyperlinkEnter" | "OnHyperlinkLeave"
    )
}
