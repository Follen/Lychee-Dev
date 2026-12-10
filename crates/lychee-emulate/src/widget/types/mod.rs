// Ported from Osso/wow-ui-sim@41075c914c807886967b55ec20cd2d894370fee0 (crates/sim-widget/src/widget/mod.rs, GPL-3.0-only).
//! Profile-neutral widget types and identities.
pub mod anchor;
pub mod frame_enums;
pub mod frame_types;
pub mod simple_html;
pub use anchor::{Anchor, AnchorPoint};
pub use frame_enums::{DrawLayer, FrameStrata};
pub use frame_types::*;

macro_rules! widget_types {
    ($($kind:ident => $($alias:literal)|+;)+) => {
        /// Widget types supported by the simulator, in discriminant order.
        #[repr(u8)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum WidgetType { $($kind,)+ WorldFrame }

        impl WidgetType {
            pub fn from_str(s: &str) -> Option<Self> {
                match s.to_ascii_lowercase().as_str() {
                    $($($alias)|+ => Some(Self::$kind),)+
                    _ => None,
                }
            }

            pub fn as_str(&self) -> &'static str {
                match self {
                    $(Self::$kind => stringify!($kind),)+
                    // WorldFrame is internal and presents itself as a Frame.
                    Self::WorldFrame => "Frame",
                }
            }
        }
    };
}

widget_types! {
    Frame => "frame" | "eventframe" | "checkout" | "archaeologydigsiteframe"
        | "browser" | "fogofwarframe" | "movieframe" | "offscreenframe" | "questpoiframe"
        | "scenariopoiframe" | "unitpositionframe";
    Button => "button" | "dropdownbutton" | "itembutton" | "containedalertframe";
    FontString => "fontstring";
    Texture => "texture";
    Line => "line";
    EditBox => "editbox";
    ScrollFrame => "scrollframe";
    Slider => "slider";
    CheckButton => "checkbutton";
    StatusBar => "statusbar";
    Cooldown => "cooldown";
    Model => "model";
    ModelScene => "modelscene";
    PlayerModel => "playermodel" | "cinematicmodel" | "tabardmodel" | "dressupmodel";
    ColorSelect => "colorselect";
    MessageFrame => "messageframe" | "scrollingmessageframe";
    SimpleHTML => "simplehtml";
    GameTooltip => "gametooltip";
    Minimap => "minimap";
}

#[cfg(test)]
mod tests {
    use super::WidgetType;

    #[test]
    fn widget_type_as_str_returns_wow_object_type_names() {
        assert_eq!(WidgetType::Frame.as_str(), "Frame");
        assert_eq!(WidgetType::Button.as_str(), "Button");
        assert_eq!(WidgetType::FontString.as_str(), "FontString");
        assert_eq!(WidgetType::Texture.as_str(), "Texture");
        assert_eq!(WidgetType::Line.as_str(), "Line");
        assert_eq!(WidgetType::EditBox.as_str(), "EditBox");
        assert_eq!(WidgetType::ScrollFrame.as_str(), "ScrollFrame");
        assert_eq!(WidgetType::Slider.as_str(), "Slider");
        assert_eq!(WidgetType::CheckButton.as_str(), "CheckButton");
        assert_eq!(WidgetType::StatusBar.as_str(), "StatusBar");
        assert_eq!(WidgetType::Cooldown.as_str(), "Cooldown");
        assert_eq!(WidgetType::Model.as_str(), "Model");
        assert_eq!(WidgetType::ModelScene.as_str(), "ModelScene");
        assert_eq!(WidgetType::PlayerModel.as_str(), "PlayerModel");
        assert_eq!(WidgetType::ColorSelect.as_str(), "ColorSelect");
        assert_eq!(WidgetType::MessageFrame.as_str(), "MessageFrame");
        assert_eq!(WidgetType::SimpleHTML.as_str(), "SimpleHTML");
        assert_eq!(WidgetType::GameTooltip.as_str(), "GameTooltip");
        assert_eq!(WidgetType::Minimap.as_str(), "Minimap");
        assert_eq!(WidgetType::WorldFrame.as_str(), "Frame");
    }
}
