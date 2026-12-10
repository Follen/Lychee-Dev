use crate::scene::{HostInputEvent, MouseButton};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct InputState {
    held: u8,
    composing: bool,
    echo: VecDeque<u16>,
    high: Option<u16>,
    pub events: Vec<HostInputEvent>,
}
impl InputState {
    pub fn pressed(&self) -> bool {
        self.held != 0
    }
    pub fn button(&mut self, b: MouseButton, pos: [i32; 2], down: bool) {
        let mask = 1 << (b as u8);
        if down {
            self.held |= mask;
            self.events.push(HostInputEvent::MouseDown(b, pos));
        } else {
            self.held &= !mask;
            self.events.push(HostInputEvent::MouseUp(b, pos));
        }
    }
    pub fn blur(&mut self) {
        self.held = 0;
        self.end();
        self.echo.clear();
        self.high = None;
        self.events.push(HostInputEvent::FocusLost);
    }
    pub fn key(&mut self, v: u32, down: bool) {
        if down {
            self.echo.clear();
            self.events.push(HostInputEvent::KeyDown(v));
        } else {
            self.events.push(HostInputEvent::KeyUp(v));
        }
    }
    pub fn start(&mut self) {
        self.composing = true;
        self.echo.clear();
        self.events.push(HostInputEvent::ImePreedit {
            text: String::new(),
            cursor: 0,
        });
    }
    pub fn preedit(&mut self, s: String, utf16_cursor: i32) {
        self.composing = true;
        let mut units = 0;
        let cursor = s
            .chars()
            .take_while(|c| {
                units += c.len_utf16();
                units <= usize::try_from(utf16_cursor).unwrap_or(usize::MAX)
            })
            .count();
        self.events
            .push(HostInputEvent::ImePreedit { text: s, cursor });
    }
    pub fn commit(&mut self, s: String) {
        self.composing = false;
        self.echo = s.encode_utf16().collect();
        self.events.push(HostInputEvent::ImeCommit(s));
    }
    pub fn end(&mut self) {
        if self.composing {
            self.events.push(HostInputEvent::ImeCancel);
        }
        self.composing = false;
    }
    pub fn character(&mut self, unit: u16) {
        if self.echo.front() == Some(&unit) {
            self.echo.pop_front();
            return;
        }
        self.echo.clear();
        if let Some(high) = self.high.take() {
            if (0xdc00..=0xdfff).contains(&unit) {
                let scalar =
                    0x10000 + ((u32::from(high) - 0xd800) << 10) + (u32::from(unit) - 0xdc00);
                self.events.push(HostInputEvent::Char(
                    char::from_u32(scalar).unwrap_or(char::REPLACEMENT_CHARACTER),
                ));
                return;
            }
            self.events
                .push(HostInputEvent::Char(char::REPLACEMENT_CHARACTER));
        }
        if (0xd800..=0xdbff).contains(&unit) {
            self.high = Some(unit);
        } else {
            self.events.push(HostInputEvent::Char(
                char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER),
            ));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn composition_echo_and_surrogate_input() {
        let mut s = InputState::default();
        s.start();
        s.preedit("中😀文".into(), 3);
        s.commit("中".into());
        s.end();
        for unit in "中😀".encode_utf16() {
            s.character(unit);
        }
        assert_eq!(
            s.events,
            [
                HostInputEvent::ImePreedit {
                    text: "".into(),
                    cursor: 0
                },
                HostInputEvent::ImePreedit {
                    text: "中😀文".into(),
                    cursor: 2
                },
                HostInputEvent::ImeCommit("中".into()),
                HostInputEvent::Char('😀')
            ]
        );
    }
    #[test]
    fn lost_focus_clears_capture_and_composition() {
        let mut s = InputState::default();
        s.button(MouseButton::Left, [0, 0], true);
        s.start();
        s.blur();
        assert!(!s.pressed());
        assert!(
            s.events
                .ends_with(&[HostInputEvent::ImeCancel, HostInputEvent::FocusLost])
        );
    }
}
