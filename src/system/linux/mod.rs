//! Linux, phase N9. X11 first, then Wayland.
//!
//! The pieces are built one at a time, in the order screen, control, safety,
//! character, voice, actions. Until a piece is built and tried on a real
//! computer, it says so plainly and the abilities stay off.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use super::{Abilities, Front, Launch, OpenWindow, System, WindowAction};
use crate::{
    guard::Inbox,
    input::Input,
    screen::{Monitor, Picture},
};

mod clipboard;
mod input;
mod open;
mod open_windows;
mod screen;
mod session;
mod sound;
mod stage;
mod talk_key;
#[cfg(test)]
mod tests;
mod things;
mod unpack;
mod watch;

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

    fn send(&self, input: Input) -> Result<(), String> {
        input::send(input)
    }

    fn watch(&self, inbox: Inbox) -> Result<(), String> {
        watch::start(inbox)
    }

    fn watching(&self) -> bool {
        watch::alive()
    }

    fn hands_down(&self) -> bool {
        input::anything_down()
    }

    fn watch_tab(&self, when: Option<(Duration, Duration)>) -> bool {
        watch::watch_tab(when)
    }

    fn name_at(&self, x: i32, y: i32) -> Option<String> {
        things::at(x, y)
    }

    fn area_at(&self, x: i32, y: i32) -> Option<crate::screen::Rect> {
        things::area(x, y)
    }

    fn things(&self, window: &Front) -> Option<Vec<super::Thing>> {
        things::in_window(window)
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

    fn stage(&self, hidden: bool) -> Result<Box<dyn super::Stage>, String> {
        stage::make(hidden)
    }

    fn touches(&self) -> Vec<super::Touch> {
        watch::touches()
    }

    fn free_area(&self, monitor: &Monitor) -> crate::screen::Rect {
        screen::free_area(monitor)
    }

    fn copy(&self, text: &str) -> Result<(), String> {
        clipboard::copy(text)
    }

    fn microphone(&self, out: mpsc::SyncSender<super::Caught>) -> Option<Box<dyn Send>> {
        Some(sound::microphone(out))
    }

    fn speaker(&self) -> Option<Arc<dyn super::Speaker>> {
        sound::speaker()
    }

    fn talk_key(
        &self,
        key: crate::voice::settings::TalkKey,
        out: mpsc::Sender<bool>,
    ) -> Result<(), String> {
        talk_key::watch(key, out)
    }

    fn speaks(&self) -> bool {
        true
    }

    fn voice_process(&self, folder: &Path) -> Result<(), String> {
        super::voice_process::serve(folder)
    }

    fn knows_voices(&self) -> bool {
        true
    }

    fn who_process(&self, folder: &Path) -> Result<(), String> {
        super::who_process::serve(folder)
    }

    fn big_folder(&self) -> Option<PathBuf> {
        self.data_folder()
    }

    fn unpack(&self, archive: &Path, names: &[String], into: &Path) -> Result<(), String> {
        unpack::unpack(archive, names, into)
    }

    fn data_folder(&self) -> Option<PathBuf> {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| Some(std::env::home_dir()?.join(".local/share")))?;
        Some(base.join("mikuda"))
    }

    fn sound_devices(&self) -> (bool, bool) {
        sound::devices()
    }

    fn apps(&self) -> Vec<(String, Launch)> {
        open::apps()
    }

    fn is_ours(&self, front: &Front) -> bool {
        screen::is_ours(front)
    }
}
