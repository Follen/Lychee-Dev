//! Native widget types and the generated `Simple*API` classes that implement them.
//!
//! Blizzard's generated documentation describes each widget method on an API class
//! (`SimpleStatusBarAPI.SetValue`) but does not record which classes a widget type
//! inherits. This table holds the client's widget hierarchy so callers can resolve a
//! receiver such as `StatusBar:SetValue` to exactly the classes that implement it.

struct Widget {
    name: &'static str,
    parent: Option<&'static str>,
    classes: &'static [&'static str],
}

const fn widget(
    name: &'static str,
    parent: Option<&'static str>,
    classes: &'static [&'static str],
) -> Widget {
    Widget {
        name,
        parent,
        classes,
    }
}

const WIDGETS: &[Widget] = &[
    widget("Object", None, &["SimpleObjectAPI"]),
    widget(
        "FrameScriptObject",
        Some("Object"),
        &["SimpleFrameScriptObjectAPI"],
    ),
    widget(
        "ScriptRegion",
        Some("FrameScriptObject"),
        &[
            "SimpleScriptRegionAPI",
            "SimpleScriptRegionResizingAPI",
            "SimpleAnimatableObjectAPI",
        ],
    ),
    widget("Region", Some("ScriptRegion"), &["SimpleRegionAPI"]),
    widget("TextureBase", Some("Region"), &["SimpleTextureBaseAPI"]),
    widget("Texture", Some("TextureBase"), &["SimpleTextureAPI"]),
    widget(
        "MaskTexture",
        Some("TextureBase"),
        &["SimpleMaskTextureAPI"],
    ),
    widget("Line", Some("TextureBase"), &["SimpleLineAPI"]),
    widget("FontString", Some("Region"), &["SimpleFontStringAPI"]),
    widget(
        "VectorGraphics",
        Some("Region"),
        &["SimpleVectorGraphicsAPI"],
    ),
    widget("Font", Some("FrameScriptObject"), &["SimpleFontAPI"]),
    widget("Frame", Some("ScriptRegion"), &["SimpleFrameAPI"]),
    widget("Button", Some("Frame"), &["SimpleButtonAPI"]),
    widget("CheckButton", Some("Button"), &["SimpleCheckboxAPI"]),
    widget("StatusBar", Some("Frame"), &["SimpleStatusBarAPI"]),
    widget("Slider", Some("Frame"), &["SimpleSliderAPI"]),
    widget("EditBox", Some("Frame"), &["SimpleEditBoxAPI"]),
    widget("ScrollFrame", Some("Frame"), &["SimpleScrollFrameAPI"]),
    widget("MessageFrame", Some("Frame"), &["SimpleMessageFrameAPI"]),
    widget("SimpleHTML", Some("Frame"), &["SimpleHTMLAPI"]),
    widget("ColorSelect", Some("Frame"), &["SimpleColorSelectAPI"]),
    widget("Cooldown", Some("Frame"), &["FrameAPICooldown"]),
    widget("GameTooltip", Some("Frame"), &["FrameAPITooltip"]),
    widget("Model", Some("Frame"), &["SimpleModelAPI"]),
    widget(
        "PlayerModel",
        Some("Model"),
        &["FrameAPICharacterModelBase"],
    ),
    widget(
        "DressUpModel",
        Some("PlayerModel"),
        &["FrameAPIDressUpModel"],
    ),
    widget(
        "TabardModel",
        Some("PlayerModel"),
        &["FrameAPITabardModel", "FrameAPITabardModelBase"],
    ),
    widget(
        "CinematicModel",
        Some("PlayerModel"),
        &["FrameAPICinematicModel"],
    ),
    widget("ModelFFX", Some("Model"), &["SimpleModelFFXAPI"]),
    widget("ModelScene", Some("Frame"), &["FrameAPIModelSceneFrame"]),
    widget(
        "ModelSceneActor",
        Some("Object"),
        &[
            "FrameAPIModelSceneFrameActor",
            "FrameAPIModelSceneFrameActorBase",
        ],
    ),
    widget("Browser", Some("Frame"), &["SimpleBrowserAPI"]),
    widget("Minimap", Some("Frame"), &["MinimapFrameAPI"]),
    widget("MovieFrame", Some("Frame"), &["SimpleMovieAPI"]),
    widget(
        "OffScreenFrame",
        Some("Frame"),
        &["SimpleOffScreenFrameAPI"],
    ),
    widget("FogOfWarFrame", Some("Frame"), &["FrameAPIFogOfWarFrame"]),
    widget(
        "UnitPositionFrame",
        Some("Frame"),
        &["FrameAPIUnitPositionFrame"],
    ),
    widget("MapScene", Some("Frame"), &["SimpleMapSceneAPI"]),
    widget("Blob", Some("Frame"), &["FrameAPIBlob"]),
    widget("QuestPOIFrame", Some("Blob"), &["FrameAPIQuestPOI"]),
    widget("ScenarioPOIFrame", Some("Blob"), &["FrameAPIScenarioPOI"]),
    widget(
        "ArchaeologyDigSiteFrame",
        Some("Blob"),
        &["FrameAPIArchaeologyDigSiteFrame"],
    ),
    widget("Checkout", Some("Frame"), &["FrameAPISimpleCheckout"]),
    widget("AnimationGroup", Some("Object"), &["SimpleAnimGroupAPI"]),
    widget("Animation", Some("Object"), &["SimpleAnimAPI"]),
    widget("Alpha", Some("Animation"), &["SimpleAnimAlphaAPI"]),
    widget("Rotation", Some("Animation"), &["SimpleAnimRotationAPI"]),
    widget("Scale", Some("Animation"), &["SimpleAnimScaleAPI"]),
    widget("LineScale", Some("Animation"), &["SimpleAnimScaleLineAPI"]),
    widget(
        "Translation",
        Some("Animation"),
        &["SimpleAnimTranslationAPI"],
    ),
    widget(
        "LineTranslation",
        Some("Animation"),
        &["SimpleAnimTranslationLineAPI"],
    ),
    widget("Path", Some("Animation"), &["SimpleAnimPathAPI"]),
    widget("FlipBook", Some("Animation"), &["SimpleAnimFlipBookAPI"]),
    widget(
        "TextureCoordTranslation",
        Some("Animation"),
        &["SimpleAnimTextureCoordTranslationAPI"],
    ),
    widget(
        "VertexColor",
        Some("Animation"),
        &["SimpleAnimVertexColorAPI"],
    ),
    widget(
        "RadialProgress",
        Some("Animation"),
        &["SimpleAnimRadialProgressAPI"],
    ),
    widget("ControlPoint", Some("Object"), &["SimpleControlPointAPI"]),
];

/// XML intrinsic tags and `CreateFrame` types that behave like a native widget.
const ALIASES: &[(&str, &str)] = &[
    ("Checkbox", "CheckButton"),
    ("ItemButton", "Button"),
    ("DropdownButton", "Button"),
    ("EventButton", "Button"),
    ("ContainedAlertFrame", "Button"),
    ("EventFrame", "Frame"),
    ("EventEditBox", "EditBox"),
    ("ScrollingMessageFrame", "Frame"),
    ("WorldFrame", "Frame"),
    ("ModelSceneFrame", "ModelScene"),
    ("ArchaeologyDigSite", "ArchaeologyDigSiteFrame"),
];

fn find(name: &str) -> Option<&'static Widget> {
    let name = ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(name))
        .map_or(name, |(_, target)| target);
    WIDGETS
        .iter()
        .find(|widget| widget.name.eq_ignore_ascii_case(name))
}

/// The canonical native widget type for a `CreateFrame` type or XML tag.
pub fn canonical_widget(name: &str) -> Option<&'static str> {
    find(name).map(|widget| widget.name)
}

/// API classes implementing a widget, from the most specific to `SimpleObjectAPI`.
pub fn api_classes(widget: &str) -> Vec<&'static str> {
    let mut classes = Vec::new();
    let mut current = find(widget);
    while let Some(widget) = current {
        classes.extend(widget.classes);
        current = widget.parent.and_then(find);
    }
    classes
}

/// The most specific widget type whose own classes include an API class.
pub fn class_widget(class: &str) -> Option<&'static str> {
    WIDGETS
        .iter()
        .find(|widget| widget.classes.contains(&class))
        .map(|widget| widget.name)
}

/// All widget types and their direct parents, for definition emitters.
pub fn hierarchy()
-> impl Iterator<Item = (&'static str, Option<&'static str>, &'static [&'static str])> {
    WIDGETS
        .iter()
        .map(|widget| (widget.name, widget.parent, widget.classes))
}

/// Qualified name of the first class in a widget's chain that documents `method`.
pub fn resolve_method(
    widget: &str,
    method: &str,
    documented: impl Fn(&str) -> bool,
) -> Option<String> {
    api_classes(widget)
        .into_iter()
        .map(|class| format!("{class}.{method}"))
        .find(|name| documented(name))
}

/// Whether an inherited template list makes a frame protected (secure).
pub fn is_protected_template(template: &str) -> bool {
    template.split(',').map(str::trim).any(|name| {
        name.starts_with("Secure")
            || name.contains("SecureTemplate")
            || name.contains("SecureHandler")
            || name.ends_with("SecureActionButtonTemplate")
            || matches!(
                name,
                "ActionButtonTemplate" | "ActionBarButtonTemplate" | "SecureFrameTemplate"
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bar_resolves_to_its_own_class_before_frame() {
        let classes = api_classes("StatusBar");
        assert_eq!(classes.first(), Some(&"SimpleStatusBarAPI"));
        assert!(classes.contains(&"SimpleFrameAPI"));
        assert!(!classes.contains(&"SimpleSliderAPI"));
        assert_eq!(class_widget("SimpleFontStringAPI"), Some("FontString"));
        assert_eq!(canonical_widget("eventframe"), Some("Frame"));
    }

    #[test]
    fn secure_templates_are_protected() {
        assert!(is_protected_template(
            "SecureActionButtonTemplate, SecureHandlerClickTemplate"
        ));
        assert!(!is_protected_template("BackdropTemplate"));
        assert!(!is_protected_template("UIPanelButtonTemplate"));
    }
}
