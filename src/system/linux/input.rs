//! Mouse and keyboard, sent through the X11 test extension (XTest).
//!
//! X11 sends keys, not letters. A letter that is not on the keyboard is
//! put on an unused key for a moment, the app is given time to notice,
//! and everything is put back afterwards. That is how Bangla and emoji
//! are typed. Every event is counted before it is sent, so the watcher
//! can tell Mikuda's own input from another program's.

use std::{
    sync::{Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
            KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

use super::{screen, session, watch};
use crate::input::{Button, Input, Key};

/// How long an app may need to notice a changed keyboard mapping.
const SETTLE: Duration = Duration::from_millis(34);

struct Hands {
    conn: RustConnection,
    screen: usize,
    /// Keysyms by keycode, from the server's own mapping.
    keysyms: Vec<u32>,
    per_keycode: usize,
    first_keycode: u8,
    mapped_at: Instant,
    /// An unused keycode, for letters the keyboard does not have.
    spare: Option<u8>,
}

fn hands() -> &'static Mutex<Option<Hands>> {
    static HANDS: OnceLock<Mutex<Option<Hands>>> = OnceLock::new();
    HANDS.get_or_init(|| Mutex::new(None))
}

impl Hands {
    fn open() -> Result<Self, String> {
        let (conn, screen) = session::connect()?;
        let mut hands = Hands {
            conn,
            screen,
            keysyms: Vec::new(),
            per_keycode: 0,
            first_keycode: 0,
            mapped_at: Instant::now() - Duration::from_secs(10),
            spare: None,
        };
        hands.remap()?;
        Ok(hands)
    }

    /// Read the keyboard mapping again. The user may have changed layout.
    fn remap(&mut self) -> Result<(), String> {
        let setup = self.conn.setup();
        let (first, last) = (setup.min_keycode, setup.max_keycode);
        let reply = self
            .conn
            .get_keyboard_mapping(first, last - first + 1)
            .map_err(|_| "The keyboard could not be asked.".to_string())?
            .reply()
            .map_err(|_| "The keyboard did not answer.".to_string())?;
        self.first_keycode = first;
        self.per_keycode = usize::from(reply.keysyms_per_keycode);
        self.keysyms = reply.keysyms;
        self.mapped_at = Instant::now();
        self.spare = (first..=last)
            .rev()
            .find(|keycode| self.levels(*keycode).iter().all(|keysym| *keysym == 0));
        Ok(())
    }

    fn levels(&self, keycode: u8) -> &[u32] {
        let at = usize::from(keycode - self.first_keycode) * self.per_keycode;
        self.keysyms.get(at..at + self.per_keycode).unwrap_or(&[])
    }

    /// The keycode and level a keysym lives at, if the keyboard has it.
    fn find(&self, keysym: u32) -> Option<(u8, usize)> {
        let count = self.keysyms.len() / self.per_keycode.max(1);
        let last = usize::from(self.first_keycode) + count;
        (usize::from(self.first_keycode)..last).find_map(|keycode| {
            let keycode = keycode as u8;
            self.levels(keycode)
                .iter()
                .position(|found| *found == keysym)
                .map(|level| (keycode, level))
        })
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<(), String> {
        // Only presses and motion are counted: the watcher is not told
        // about every synthetic release.
        if matches!(
            kind,
            KEY_PRESS_EVENT | BUTTON_PRESS_EVENT | MOTION_NOTIFY_EVENT
        ) {
            watch::expect_ours();
        }
        self.conn
            .xtest_fake_input(
                kind,
                detail,
                x11rb::CURRENT_TIME,
                screen::root(&self.conn, self.screen),
                x,
                y,
                0,
            )
            .map_err(|_| "The input could not be sent.".to_string())?;
        self.conn
            .flush()
            .map_err(|_| "The input could not be sent.".to_string())
    }

    fn key(&self, keycode: u8, down: bool) -> Result<(), String> {
        self.fake(
            if down {
                KEY_PRESS_EVENT
            } else {
                KEY_RELEASE_EVENT
            },
            keycode,
            0,
            0,
        )
    }

    /// Press a keysym the keyboard has, with Shift when it lives upstairs.
    fn press_known(&self, keycode: u8, level: usize, down: bool) -> Result<(), String> {
        if level == 1 {
            let shift = self
                .find(0xffe1)
                .map(|(keycode, _)| keycode)
                .ok_or("This keyboard has no Shift key.")?;
            if down {
                self.key(shift, true)?;
                self.key(keycode, true)
            } else {
                self.key(keycode, false)?;
                self.key(shift, false)
            }
        } else if level == 0 {
            self.key(keycode, down)
        } else {
            Err("This keyboard keeps that key too deep.".into())
        }
    }

    /// One character as text, in any language.
    fn text(&mut self, letter: char) -> Result<(), String> {
        if self.mapped_at.elapsed() > Duration::from_secs(1) {
            self.remap()?;
        }
        let keysym = if (letter as u32) < 0x100 {
            letter as u32
        } else {
            0x0100_0000 + letter as u32
        };
        if let Some((keycode, level)) = self.find(keysym)
            && level <= 1
        {
            self.press_known(keycode, level, true)?;
            return self.press_known(keycode, level, false);
        }
        // Not on this keyboard: borrow an unused key for a moment.
        let spare = self
            .spare
            .ok_or("This keyboard has no spare key for that letter.")?;
        self.conn
            .change_keyboard_mapping(1, spare, 1, &[keysym])
            .map_err(|_| "The keyboard could not be changed.".to_string())?;
        self.conn.flush().ok();
        thread::sleep(SETTLE);
        let sent = self.key(spare, true).and_then(|()| self.key(spare, false));
        thread::sleep(Duration::from_millis(10));
        // Put it back, unless the user changed the layout meanwhile: then
        // the spare key is no longer ours to restore.
        if self.levels(spare).iter().all(|found| *found == 0) {
            let _ = self.conn.change_keyboard_mapping(1, spare, 1, &[0]);
            let _ = self.conn.flush();
        }
        sent
    }

    fn send(&mut self, input: Input) -> Result<(), String> {
        match input {
            Input::KeyDown(key) => self.key_named(key, true),
            Input::KeyUp(key) => self.key_named(key, false),
            Input::Text(letter) => self.text(letter),
            Input::MoveTo(x, y) => self.fake(MOTION_NOTIFY_EVENT, 0, x as i16, y as i16),
            Input::ButtonDown(button) => self.fake(BUTTON_PRESS_EVENT, button_number(button), 0, 0),
            Input::ButtonUp(button) => self.fake(BUTTON_RELEASE_EVENT, button_number(button), 0, 0),
            Input::Scroll(steps) => {
                // Up is positive. One step is one notch of the wheel.
                let button = if steps >= 0 { 4 } else { 5 };
                for _ in 0..steps.unsigned_abs() {
                    self.fake(BUTTON_PRESS_EVENT, button, 0, 0)?;
                    self.fake(BUTTON_RELEASE_EVENT, button, 0, 0)?;
                }
                Ok(())
            }
        }
    }

    fn key_named(&mut self, key: Key, down: bool) -> Result<(), String> {
        if self.mapped_at.elapsed() > Duration::from_secs(1) {
            self.remap()?;
        }
        let keysym = keysym_of(key);
        let (keycode, level) = self.find(keysym).ok_or("This keyboard has no such key.")?;
        self.press_known(keycode, level, down)
    }
}

fn button_number(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
    }
}

/// The X11 keysym for a named key. Letters are small, as `Key` promises.
fn keysym_of(key: Key) -> u32 {
    match key {
        Key::Ctrl => 0xffe3,
        Key::Alt => 0xffe9,
        Key::Shift => 0xffe1,
        Key::Win => 0xffeb,
        Key::RightCtrl => 0xffe4,
        Key::RightAlt => 0xfe03,
        Key::Enter => 0xff0d,
        Key::Tab => 0xff09,
        Key::Space => 0x0020,
        Key::Esc => 0xff1b,
        Key::Backspace => 0xff08,
        Key::Delete => 0xffff,
        Key::Insert => 0xff63,
        Key::Home => 0xff50,
        Key::End => 0xff57,
        Key::PageUp => 0xff55,
        Key::PageDown => 0xff56,
        Key::Up => 0xff52,
        Key::Down => 0xff54,
        Key::Left => 0xff51,
        Key::Right => 0xff53,
        Key::CapsLock => 0xffe5,
        Key::PrintScreen => 0xff61,
        Key::F(number) => 0xffbe + u32::from(number) - 1,
        Key::Char(letter) => letter as u32,
    }
}

pub fn send(input: Input) -> Result<(), String> {
    let mut hands = hands().lock().unwrap_or_else(|e| e.into_inner());
    if hands.is_none() {
        *hands = Some(Hands::open()?);
    }
    let result = hands.as_mut().unwrap().send(input);
    if result.is_err() {
        // The connection may be gone; the next send opens a fresh one.
        *hands = None;
    }
    result
}

/// Whether any key or button is down. It does not keep which.
pub fn anything_down() -> bool {
    let Ok((conn, screen)) = session::connect() else {
        return false;
    };
    let keys = conn
        .query_keymap()
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|reply| reply.keys.iter().any(|byte| *byte != 0));
    let buttons = conn
        .query_pointer(screen::root(&conn, screen))
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .is_some_and(|reply| {
            use x11rb::protocol::xproto::KeyButMask;
            reply.mask.contains(KeyButMask::BUTTON1)
                || reply.mask.contains(KeyButMask::BUTTON2)
                || reply.mask.contains(KeyButMask::BUTTON3)
                || reply.mask.contains(KeyButMask::BUTTON4)
                || reply.mask.contains(KeyButMask::BUTTON5)
        });
    keys || buttons
}

/// The keysym a key press means, with Shift and Caps Lock as they were.
/// Used by the text box to read what the user typed.
pub fn keysym_at(
    conn: &RustConnection,
    keycode: u8,
    state: x11rb::protocol::xproto::KeyButMask,
) -> Option<u32> {
    use x11rb::protocol::xproto::KeyButMask;
    let reply = conn.get_keyboard_mapping(keycode, 1).ok()?.reply().ok()?;
    let levels = &reply.keysyms;
    let shifted = state.contains(KeyButMask::SHIFT) != state.contains(KeyButMask::LOCK);
    let level = if shifted && levels.len() > 1 && levels[1] != 0 {
        1
    } else {
        0
    };
    levels.get(level).copied().filter(|keysym| *keysym != 0)
}

/// The keycode that carries a keysym, for grabbing a key by name.
pub fn keycode_of(conn: &RustConnection, keysym: u32) -> Option<u8> {
    let setup = conn.setup();
    let first = setup.min_keycode;
    let count = setup.max_keycode - first + 1;
    let reply = conn.get_keyboard_mapping(first, count).ok()?.reply().ok()?;
    let per = usize::from(reply.keysyms_per_keycode).max(1);
    reply
        .keysyms
        .chunks(per)
        .position(|levels| levels.first() == Some(&keysym))
        .map(|at| first + at as u8)
}
