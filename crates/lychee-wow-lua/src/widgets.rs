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
    create_frame_overload: bool,
}

macro_rules! widgets {
    ($( $name:ident $(: $parent:ident)? => [$($class:ident),+] $($overload:ident)?; )+) => {
        &[$(Widget {
            name: stringify!($name),
            parent: widgets!(@parent $($parent)?),
            classes: &[$(stringify!($class)),+],
            create_frame_overload: widgets!(@overload $($overload)?),
        }),+]
    };
    (@overload create_frame) => { true };
    (@overload) => { false };
    (@parent $name:ident) => { Some(stringify!($name)) };
    (@parent) => { None };
}

const WIDGETS: &[Widget] = widgets! {
    Object => [SimpleObjectAPI];
    FrameScriptObject: Object => [SimpleFrameScriptObjectAPI];
    ScriptRegion: FrameScriptObject => [SimpleScriptRegionAPI, SimpleScriptRegionResizingAPI, SimpleAnimatableObjectAPI];
    Region: ScriptRegion => [SimpleRegionAPI];
    TextureBase: Region => [SimpleTextureBaseAPI];
    Texture: TextureBase => [SimpleTextureAPI];
    MaskTexture: TextureBase => [SimpleMaskTextureAPI];
    Line: TextureBase => [SimpleLineAPI];
    FontString: Region => [SimpleFontStringAPI];
    VectorGraphics: Region => [SimpleVectorGraphicsAPI];
    Font: FrameScriptObject => [SimpleFontAPI];
    Frame: ScriptRegion => [SimpleFrameAPI] create_frame;
    Button: Frame => [SimpleButtonAPI] create_frame;
    CheckButton: Button => [SimpleCheckboxAPI] create_frame;
    StatusBar: Frame => [SimpleStatusBarAPI] create_frame;
    Slider: Frame => [SimpleSliderAPI] create_frame;
    EditBox: Frame => [SimpleEditBoxAPI] create_frame;
    ScrollFrame: Frame => [SimpleScrollFrameAPI] create_frame;
    MessageFrame: Frame => [SimpleMessageFrameAPI] create_frame;
    SimpleHTML: Frame => [SimpleHTMLAPI] create_frame;
    ColorSelect: Frame => [SimpleColorSelectAPI] create_frame;
    Cooldown: Frame => [FrameAPICooldown] create_frame;
    GameTooltip: Frame => [FrameAPITooltip] create_frame;
    Model: Frame => [SimpleModelAPI] create_frame;
    PlayerModel: Model => [FrameAPICharacterModelBase] create_frame;
    DressUpModel: PlayerModel => [FrameAPIDressUpModel] create_frame;
    TabardModel: PlayerModel => [FrameAPITabardModel, FrameAPITabardModelBase];
    CinematicModel: PlayerModel => [FrameAPICinematicModel];
    ModelFFX: Model => [SimpleModelFFXAPI];
    ModelScene: Frame => [FrameAPIModelSceneFrame] create_frame;
    ModelSceneActor: Object => [FrameAPIModelSceneFrameActor, FrameAPIModelSceneFrameActorBase];
    Browser: Frame => [SimpleBrowserAPI];
    Minimap: Frame => [MinimapFrameAPI] create_frame;
    MovieFrame: Frame => [SimpleMovieAPI];
    OffScreenFrame: Frame => [SimpleOffScreenFrameAPI];
    FogOfWarFrame: Frame => [FrameAPIFogOfWarFrame];
    UnitPositionFrame: Frame => [FrameAPIUnitPositionFrame];
    MapScene: Frame => [SimpleMapSceneAPI];
    Blob: Frame => [FrameAPIBlob];
    QuestPOIFrame: Blob => [FrameAPIQuestPOI];
    ScenarioPOIFrame: Blob => [FrameAPIScenarioPOI];
    ArchaeologyDigSiteFrame: Blob => [FrameAPIArchaeologyDigSiteFrame];
    Checkout: Frame => [FrameAPISimpleCheckout];
    AnimationGroup: Object => [SimpleAnimGroupAPI];
    Animation: Object => [SimpleAnimAPI];
    Alpha: Animation => [SimpleAnimAlphaAPI];
    Rotation: Animation => [SimpleAnimRotationAPI];
    Scale: Animation => [SimpleAnimScaleAPI];
    LineScale: Animation => [SimpleAnimScaleLineAPI];
    Translation: Animation => [SimpleAnimTranslationAPI];
    LineTranslation: Animation => [SimpleAnimTranslationLineAPI];
    Path: Animation => [SimpleAnimPathAPI];
    FlipBook: Animation => [SimpleAnimFlipBookAPI];
    TextureCoordTranslation: Animation => [SimpleAnimTextureCoordTranslationAPI];
    VertexColor: Animation => [SimpleAnimVertexColorAPI];
    RadialProgress: Animation => [SimpleAnimRadialProgressAPI];
    ControlPoint: Object => [SimpleControlPointAPI];
};

pub(crate) fn create_frame_overloads() -> impl Iterator<Item = &'static str> {
    WIDGETS
        .iter()
        .filter(|widget| widget.create_frame_overload)
        .map(|widget| widget.name)
}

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

pub(crate) fn factory_widget(method: &str) -> Option<&'static str> {
    Some(match method {
        "CreateFontString" => "FontString",
        "CreateTexture" => "Texture",
        "CreateMaskTexture" => "MaskTexture",
        "CreateLine" => "Line",
        "CreateAnimationGroup" => "AnimationGroup",
        "CreateControlPoint" => "ControlPoint",
        "CreateAnimation" => "Animation",
        _ => return None,
    })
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
