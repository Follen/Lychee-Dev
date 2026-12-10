use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::scene::{HitRegion, UiPoint};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Button4,
    Button5,
}

impl MouseButton {
    pub const fn wow_name(self) -> &'static str {
        match self {
            Self::Left => "LeftButton",
            Self::Right => "RightButton",
            Self::Middle => "MiddleButton",
            Self::Button4 => "Button4",
            Self::Button5 => "Button5",
        }
    }
}

/// Platform-neutral input event translated from Win32 messages or headless replay scripts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HostInputEvent {
    MouseMove {
        x: f32,
        y: f32,
    },
    MouseDown {
        button: MouseButton,
        x: f32,
        y: f32,
    },
    MouseUp {
        button: MouseButton,
        x: f32,
        y: f32,
    },
    MouseClick {
        button: MouseButton,
        x: f32,
        y: f32,
    },
    MouseWheel {
        delta: f32,
        x: f32,
        y: f32,
    },
    MouseWheelHorizontal {
        delta: f32,
        x: f32,
        y: f32,
    },
    KeyDown {
        key: String,
        shift: bool,
        ctrl: bool,
        alt: bool,
    },
    KeyUp {
        key: String,
        shift: bool,
        ctrl: bool,
        alt: bool,
    },
    CharInput {
        text: String,
    },
    ImePreedit {
        text: String,
        cursor: usize,
    },
    ImeCommit {
        text: String,
    },
    ImeCancel,
    FocusLost,
}

/// Hit-test helper respecting draw order, scissor clipping, and mouse eligibility.
pub fn hit_test_regions<'a>(
    regions: &'a [HitRegion],
    point: UiPoint,
    require_wheel: bool,
) -> Vec<&'a HitRegion> {
    let mut hits: Vec<&'a HitRegion> = regions
        .iter()
        .filter(|r| {
            let eligible = if require_wheel {
                r.mouse_wheel_enabled
            } else {
                r.mouse_enabled
            };
            if !eligible || !r.rect.contains(point) {
                return false;
            }
            let [sx, sy, sr, sb] = r.scissor_rect;
            point.x >= sx as f32
                && point.x < sr as f32
                && point.y >= sy as f32
                && point.y < sb as f32
        })
        .collect();
    // Reverse draw order: highest strata -> frame_level -> creation_seq wins.
    hits.sort_by(|a, b| {
        (b.strata, b.frame_level, b.creation_seq).cmp(&(a.strata, a.frame_level, a.creation_seq))
    });
    hits
}

/// Current keyboard snapshot carried by the host input stream.
#[derive(Default)]
pub struct KeyboardState {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub pressed: std::collections::BTreeSet<String>,
}
impl KeyboardState {
    pub(crate) fn observe(&mut self, event: &HostInputEvent) {
        match event {
            HostInputEvent::KeyDown {
                key,
                shift,
                ctrl,
                alt,
            }
            | HostInputEvent::KeyUp {
                key,
                shift,
                ctrl,
                alt,
            } => {
                self.shift = *shift;
                self.control = *ctrl;
                self.alt = *alt;
                let key = key.to_ascii_uppercase();
                if matches!(event, HostInputEvent::KeyDown { .. }) {
                    self.pressed.insert(key);
                } else {
                    self.pressed.remove(&key);
                }
            }
            HostInputEvent::FocusLost => *self = Self::default(),
            _ => {}
        }
    }
}
