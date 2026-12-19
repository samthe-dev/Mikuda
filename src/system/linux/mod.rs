//! Linux, phase N9. X11 first, then Wayland.
//!
//! The pieces are built one at a time, in the order screen, control, safety,
//! character, voice, actions. Until a piece is built and tried on a real
//! computer, it says so plainly and the abilities stay off.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use super::{Abilities, Front, Launch, OpenWindow, System, WindowAction};
use crate::{
    guard::Inbox,
    input::Input,
    screen::{Monitor, Picture},
};

mod clipboard;
mod open;
mod open_windows;
mod screen;
mod session;
#[cfg(test)]
mod tests;

/// Why a screen piece cannot work yet: not built, the wrong kind of
/// session, or no desktop at all. The doctor shows these words as they are.
fn trouble() -> String {
    session::session().trouble().into()
}

pub struct Linux;

impl System for Linux {
    fn guarded_folders(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = [
            "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/boot", "/proc", "/sys", "/dev",
            "/var", "/opt", "/root", "/snap",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        if let Some(home) = std::env::home_dir() {
            all.extend([".config", ".local", ".ssh", ".gnupg"].map(|name| home.join(name)));
        }
        all
    }

    fn name(&self) -> &'static str {
        "Linux"
    }

    fn abilities(&self) -> Abilities {
        // Switched on piece by piece, only after each is tried live.
        Abilities::NONE
    }

    fn now(&self) -> Duration {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    }

    fn sleep(&self, time: Duration) {
        std::thread::sleep(time);
    }

    fn monitors(&self) -> Result<Vec<Monitor>, String> {
        screen::monitors()
    }

    fn capture(&self, monitor: &Monitor) -> Result<Picture, String> {
        screen::capture(monitor)
    }

    fn front(&self) -> Option<Front> {
        screen::front()
    }

    fn pointer(&self) -> (i32, i32) {
        screen::pointer()
    }

    fn send(&self, _: Input) -> Result<(), String> {
        Err(trouble())
    }

    fn watch(&self, _: Inbox) -> Result<(), String> {
        Err(trouble())
    }

    fn watching(&self) -> bool {
        false
    }

    fn hands_down(&self) -> bool {
        false
    }

    fn name_at(&self, _: i32, _: i32) -> Option<String> {
        None
    }

    fn windows(&self) -> Vec<OpenWindow> {
        open_windows::windows()
    }

    fn window(&self, action: WindowAction, id: &str) -> bool {
        open_windows::window(action, id)
    }

    fn open(&self, launch: &Launch) -> Result<(), String> {
        open::open(launch)
    }

    fn free_area(&self, monitor: &Monitor) -> crate::screen::Rect {
        screen::free_area(monitor)
    }

    fn copy(&self, text: &str) -> Result<(), String> {
        clipboard::copy(text)
    }

    fn apps(&self) -> Vec<(String, Launch)> {
        open::apps()
    }

    fn is_ours(&self, front: &Front) -> bool {
        screen::is_ours(front)
    }
}
