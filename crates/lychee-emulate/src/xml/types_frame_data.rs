// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-xml/src/types_frame_data.rs, GPL-3.0-only).
// Both <Ui> and <Frames> accept this set of widget tags. Preserve the enum
// order, including the scoped modifier between MapScene and Line.
macro_rules! frame_elements {
    ($(#[$doc:meta])* $name:ident { $($other:tt)* }) => {
        frame_elements!(@define [$(#[$doc])*] $name [$($other)*];
            Frame, AuraContainer, ManagedAuraContainer, Button, AuraButton,
            ItemButton, CheckButton, EditBox, ScrollFrame, Slider,
            StatusBar, GameTooltip, ColorSelect, Model, ModelScene,
            EventFrame, CinematicModel, PlayerModel, DressUpModel, Browser,
            Minimap, MessageFrame, MovieFrame, ScrollingMessageFrame, SimpleHTML,
            WorldFrame, DropDownToggleButton, DropdownButton, EventButton, EventEditBox,
            Cooldown, TaxiRouteFrame, ModelFFX, TabardModel, UiCamera,
            UnitPositionFrame, OffScreenFrame, Checkout, FogOfWarFrame, QuestPOIFrame,
            ArchaeologyDigSiteFrame, ScenarioPOIFrame, UIThemeContainerFrame, EventScrollFrame, ContainedAlertFrame,
            MapScene,
        );
    };
    (@define [$($doc:tt)*] $name:ident [$($other:tt)*]; $($tag:ident),+,) => {
        $($doc)*
        #[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
        #[serde(rename_all = "PascalCase")]
        pub enum $name {
            $($tag(FrameXml),)+
            ScopedModifier(super::types::ScopedModifierXml),
            Line(FrameXml),
            $($other)*
        }

        impl $name {
            /// Return the frame definition and the XML tag that selected it.
            pub fn as_frame_data(&self) -> Option<(&FrameXml, &'static str)> {
                match self {
                    $(Self::$tag(frame) => Some((frame, stringify!($tag))),)+
                    Self::Line(frame) => Some((frame, "Line")),
                    _ => None,
                }
            }
        }
    };
}
#[cfg(test)]
mod tests {
    use super::super::types::ScopedModifierXml;
    use super::super::{FrameElement, FrameXml, XmlElement};

    #[test]
    fn xml_element_frame_data_returns_frame_and_tag() {
        let frame = FrameXml {
            name: Some("MapSceneFrame".to_string()),
            ..FrameXml::default()
        };

        let element = XmlElement::MapScene(frame);
        let (frame_data, tag) = element
            .as_frame_data()
            .expect("MapScene should be frame-like");

        assert_eq!(tag, "MapScene");
        assert_eq!(frame_data.name.as_deref(), Some("MapSceneFrame"));
    }

    #[test]
    fn xml_element_frame_data_ignores_non_frame_variants() {
        assert!(XmlElement::Unknown.as_frame_data().is_none());
    }

    #[test]
    fn frame_element_frame_data_returns_frame_and_tag() {
        let frame = FrameXml {
            parent_key: Some("ScrollChild".to_string()),
            ..FrameXml::default()
        };

        let element = FrameElement::EventScrollFrame(frame);
        let (frame_data, tag) = element
            .as_frame_data()
            .expect("EventScrollFrame should be frame-like");

        assert_eq!(tag, "EventScrollFrame");
        assert_eq!(frame_data.parent_key.as_deref(), Some("ScrollChild"));
    }

    #[test]
    fn frame_element_frame_data_returns_primary_widget_tag() {
        let frame = FrameXml {
            name: Some("ActionButton".to_string()),
            ..FrameXml::default()
        };

        let element = FrameElement::Button(frame);
        let (frame_data, tag) = element
            .as_frame_data()
            .expect("Button should be frame-like");

        assert_eq!(tag, "Button");
        assert_eq!(frame_data.name.as_deref(), Some("ActionButton"));
    }

    #[test]
    fn frame_element_frame_data_ignores_scoped_modifier() {
        let scoped = ScopedModifierXml {
            forbidden: Some(true),
            scripts_use_given_env: None,
            add_to_secure_env: None,
            hide_from_global_env: None,
            full_lockdown: None,
            use_forbidden_object_table: None,
            allow_untainted_creation: None,
            elements: Vec::new(),
        };

        assert!(
            FrameElement::ScopedModifier(scoped)
                .as_frame_data()
                .is_none()
        );
    }
}
