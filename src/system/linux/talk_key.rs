//! Hold a key to talk.
//!
//! The key is grabbed from the X server, so it does not also reach the
//! app in front, and nothing else that is typed is seen. If another
//! program already holds it, the grab fails and Mikuda says so, rather
//! than listening to every key.

use std::{
    sync::mpsc::{Sender, sync_channel},
    thread,
};

use x11rb::{
    connection::Connection as _,
    protocol::xproto::{ConnectionExt as _, GrabMode, ModMask},
};

use super::{input, session};
use crate::voice::settings::TalkKey;

// The numbers Windows uses, as TalkKey keeps them.
const ALT: u32 = 1;
const CONTROL: u32 = 2;
const SHIFT: u32 = 4;
const WIN: u32 = 8;

/// The keysym for a TalkKey key number.
fn keysym(key: u16) -> Option<u32> {
    match key {
        0x20 => Some(0x20),
        0x30..=0x39 | 0x41..=0x5a => Some(u32::from((key as u8).to_ascii_lowercase())),
        0x70..=0x7b => Some(0xffbe + u32::from(key - 0x70)),
        _ => None,
    }
}

fn modifiers(key: &TalkKey) -> ModMask {
    let mut mask = ModMask::default();
    if key.modifiers & CONTROL != 0 {
        mask |= ModMask::CONTROL;
    }
    if key.modifiers & ALT != 0 {
        mask |= ModMask::M1;
    }
    if key.modifiers & SHIFT != 0 {
        mask |= ModMask::SHIFT;
    }
    if key.modifiers & WIN != 0 {
        mask |= ModMask::M4;
    }
    mask
}

pub fn watch(key: TalkKey, out: Sender<bool>) -> Result<(), String> {
    let (ready, registered) = sync_channel(1);
    thread::Builder::new()
        .name("mikuda-talk-key".into())
        .spawn(move || {
            let done = hold(key, &out, &ready);
            if done.is_err() {
                let _ = ready.try_send(false);
            }
        })
        .map_err(|_| "The talk key could not be watched.")?;
    match registered.recv() {
        Ok(true) => Ok(()),
        _ => Err("Another program is using the talk key.".into()),
    }
}

fn hold(
    key: TalkKey,
    out: &Sender<bool>,
    ready: &std::sync::mpsc::SyncSender<bool>,
) -> Result<(), String> {
    let (conn, screen) = session::connect()?;
    let root = super::screen::root(&conn, screen);
    let keysym = keysym(key.key).ok_or("The talk key is not a key I know.")?;
    let code = input::keycode_of(&conn, keysym).ok_or("That key is not on this keyboard.")?;
    // Caps Lock and Num Lock must not matter.
    for extra in [
        ModMask::default(),
        ModMask::LOCK,
        ModMask::M2,
        ModMask::LOCK | ModMask::M2,
    ] {
        conn.grab_key(
            false,
            root,
            modifiers(&key) | extra,
            code,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .map_err(|_| "Another program is using the talk key.")?
        .check()
        .map_err(|_| "Another program is using the talk key.")?;
    } // The grab delivers the press and the release to this connection.
    let _ = ready.send(true);
    let mut down = false;
    loop {
        let event = conn
            .wait_for_event()
            .map_err(|_| "The talk key stopped being watched.")?;
        match event {
            x11rb::protocol::Event::KeyPress(press) if press.detail == code && !down => {
                down = true;
                if out.send(true).is_err() {
                    return Ok(());
                }
            }
            x11rb::protocol::Event::KeyRelease(release) if release.detail == code && down => {
                down = false;
                if out.send(false).is_err() {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}
