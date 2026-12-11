//! Applying the viewer's mouse and keyboard events on the host computer.

use crate::protocol::{InputEvent, RemoteKey};
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use std::sync::{Arc, Mutex};

pub struct Injector {
    enigo: Enigo,
    /// Top-left of the shared monitor in virtual-desktop pixels. Shared so a
    /// monitor change mid-session moves the pointer to the right screen.
    offset: Arc<Mutex<(i32, i32)>>,
}

impl Injector {
    pub fn new(offset: Arc<Mutex<(i32, i32)>>) -> Option<Self> {
        Enigo::new(&Settings::default())
            .ok()
            .map(|enigo| Self { enigo, offset })
    }

    pub fn apply(&mut self, event: &InputEvent) {
        match event {
            InputEvent::MouseMove { x, y } => {
                let (ox, oy) = self.offset.lock().map(|o| *o).unwrap_or((0, 0));
                let _ = self.enigo.move_mouse(x + ox, y + oy, Coordinate::Abs);
            }
            InputEvent::MouseButton { button, down } => {
                let b = match button {
                    0 => Button::Left,
                    1 => Button::Right,
                    2 => Button::Middle,
                    3 => Button::Back,
                    _ => Button::Forward,
                };
                let dir = if *down { Direction::Press } else { Direction::Release };
                let _ = self.enigo.button(b, dir);
            }
            InputEvent::Wheel { dy } => {
                if *dy != 0 {
                    let _ = self.enigo.scroll(*dy, Axis::Vertical);
                }
            }
            InputEvent::Key { key, down } => {
                let dir = if *down { Direction::Press } else { Direction::Release };
                let _ = self.enigo.key(to_enigo_key(key), dir);
            }
            InputEvent::Text { text } => {
                let _ = self.enigo.text(text);
            }
        }
    }
}

fn to_enigo_key(key: &RemoteKey) -> Key {
    match key {
        RemoteKey::Char(c) => Key::Unicode(*c),
        RemoteKey::Enter => Key::Return,
        RemoteKey::Backspace => Key::Backspace,
        RemoteKey::Tab => Key::Tab,
        RemoteKey::Escape => Key::Escape,
        RemoteKey::Delete => Key::Delete,
        RemoteKey::Insert => Key::Insert,
        RemoteKey::Left => Key::LeftArrow,
        RemoteKey::Right => Key::RightArrow,
        RemoteKey::Up => Key::UpArrow,
        RemoteKey::Down => Key::DownArrow,
        RemoteKey::Home => Key::Home,
        RemoteKey::End => Key::End,
        RemoteKey::PageUp => Key::PageUp,
        RemoteKey::PageDown => Key::PageDown,
        RemoteKey::Shift => Key::Shift,
        RemoteKey::Control => Key::Control,
        RemoteKey::Alt => Key::Alt,
        RemoteKey::Meta => Key::Meta,
        RemoteKey::Space => Key::Space,
        RemoteKey::CapsLock => Key::CapsLock,
        RemoteKey::NumLock => Key::Numlock,
        RemoteKey::F(n) => match n {
            1 => Key::F1,
            2 => Key::F2,
            3 => Key::F3,
            4 => Key::F4,
            5 => Key::F5,
            6 => Key::F6,
            7 => Key::F7,
            8 => Key::F8,
            9 => Key::F9,
            10 => Key::F10,
            11 => Key::F11,
            _ => Key::F12,
        },
    }
}
