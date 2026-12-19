//! The one boundary for everything that depends on the system.
//!
//! The rest of Mikuda asks through [`System`] and never checks which system it
//! is on. Screen, input, windows and the watchers are added to the trait in the
//! phase that builds them.

use std::{
    io,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc,
        mpsc::{Sender, SyncSender},
    },
    time::Duration,
};

use crate::{
    guard::{Inbox, Whose},
    input::Input,
    screen::{Monitor, Picture, Rect},
    voice::settings::TalkKey,
};

mod covers;
mod layout;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
mod mac_keys;
mod single_file;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod together;
pub mod voice_pack;
#[cfg(any(windows, target_os = "linux"))]
mod voice_process;
#[cfg(any(windows, target_os = "linux"))]
mod who_process;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::Linux as Current;
#[cfg(target_os = "macos")]
use mac::Mac as Current;
#[cfg(windows)]
use windows::Windows as Current;

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
compile_error!("Mikuda is made for Windows, Mac and Linux only");

/// The window in front.
#[derive(Clone, Debug, PartialEq)]
pub struct Front {
    pub id: String,
    /// The program's file name without its ending.
    pub app: String,
    pub title: String,
    pub area: Rect,
    /// Runs as administrator, so a normal program cannot control it.
    pub elevated: bool,
}

/// A window with a button on the taskbar.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
pub struct OpenWindow {
    pub id: String,
    pub title: String,
    pub app: String,
    pub minimized: bool,
    pub front: bool,
}

#[allow(dead_code)] // Some are first used by a later phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Show,
    Minimize,
    Maximize,
    /// Only asks the app, which may ask about unsaved work.
    Close,
}

/// Something to open. Never through a command line, so text cannot become a
/// command.
#[allow(dead_code)] // Some are first used by a later phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    Website(String),
    /// A name in the Start menu. Never a path.
    App(String),
    /// The id of a Start menu entry, as Windows lists it.
    Entry(String),
}

impl Launch {
    pub fn target(&self) -> &str {
        match self {
            Self::Website(target) | Self::App(target) | Self::Entry(target) => target,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        let target = self.target();
        if target.chars().any(char::is_control) || target.trim() != target || target.is_empty() {
            return Err("That is not a name or address I can open.".into());
        }
        match self {
            Self::Website(address) => {
                let lower = address.to_ascii_lowercase();
                let rest = lower
                    .strip_prefix("https://")
                    .or_else(|| lower.strip_prefix("http://"))
                    .ok_or("Only http and https websites can be opened.")?;
                let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
                // A name before "@" can pretend to be the site.
                let real = !host.contains('@')
                    && host.split(':').next().is_some_and(|name| {
                        name == "localhost"
                            || (name.contains('.') && name.split('.').all(|p| !p.is_empty()))
                    });
                if !real || address.contains(char::is_whitespace) || address.contains('\\') {
                    return Err("That is not a real website address.".into());
                }
            }
            Self::App(name) | Self::Entry(name) => {
                if name.starts_with('-') || name.contains(['\\', '/', ':', '"']) {
                    return Err("Name an app, not a path or an option.".into());
                }
            }
        }
        Ok(())
    }
}

/// Something in a window that the system can name: a button, link, field
/// and the like. Its name is content, never an order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thing {
    /// In a model's words: "button", "link", "field" and so on.
    pub kind: &'static str,
    pub name: String,
    /// Where a link goes, or the page in a browser's address bar. Nothing
    /// else: other fields may hold private text.
    pub address: Option<String>,
    /// Its own shortcut, such as Ctrl+S, if the app gives one.
    pub keys: Option<String>,
    pub area: Rect,
}

/// One of Mikuda's own windows, lowest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Circles, arrows and words that show the user something.
    Drawing,
    Outline,
    Bar,
    Character,
    Cursor,
    /// The small box beside a target or our cursor: a question to click, or
    /// a message.
    Pill,
}

/// What the user did in the text box.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Typed {
    Text(String),
    Backspace,
    /// `real` is false when a program pressed it.
    Enter {
        real: bool,
    },
    Escape,
    /// The box lost the keyboard: the user went somewhere else.
    Left,
}

/// The main mouse button going down on Mikuda, or up anywhere.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Touch {
    pub down: bool,
    pub x: i32,
    pub y: i32,
    pub from: Whose,
}

/// Mikuda's own windows. Used from one thread only.
pub trait Stage {
    /// Put a picture (see-through where empty) with its top left at a place.
    /// False if it could not be shown.
    fn show(&mut self, piece: Piece, at: (i32, i32), picture: &Picture) -> bool;
    fn hide(&mut self, piece: Piece);
    /// Let clicks go through to whatever is underneath.
    fn pass_through(&mut self, piece: Piece, on: bool);
    /// Keep the windows working, and say what was typed.
    fn pump(&mut self) -> Vec<Typed>;
    /// Give the text box the keyboard. False if it could not be done.
    fn take_keyboard(&mut self) -> bool;
    /// Give it back to the app from before, if the user has not switched.
    fn give_keyboard_back(&mut self);
}

/// Samples a second from the microphone, and to the speakers. One channel.
pub const HEAR_RATE: u32 = 16_000;
pub const SAY_RATE: u32 = 24_000;
/// 20 ms from the microphone.
pub const PIECE: usize = HEAR_RATE as usize / 50;

/// What came from the microphone.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Caught {
    /// One piece.
    Sound(Vec<f32>),
    /// It went away, or could not be opened.
    Gone,
}

/// The speakers. Every method returns at once.
pub trait Speaker: Send + Sync {
    /// Play after what is already waiting.
    fn play(&self, sound: &[f32]);
    /// Be quiet now, and forget what was waiting.
    fn cut(&self);
    /// Whether something can still be heard.
    fn playing(&self) -> bool;
}

/// A folder of the user's that file actions may name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

/// True once, each time another start asked this Mikuda to close.
pub type CloseAsked = Box<dyn Fn() -> bool + Send>;

/// The user's files, for the direct actions. Nothing here ever replaces a file.
pub trait Files: Send + Sync {
    /// What is selected in a File Explorer window, or on the Desktop.
    fn selected(&self, window: Option<&str>) -> Result<Vec<PathBuf>, String>;
    fn place(&self, place: Place) -> Result<PathBuf, String>;
    /// Rename or move. Fails if something is there already.
    fn move_one(&self, from: &Path, to: &Path) -> io::Result<()>;
    /// Only ever to the Recycle Bin.
    fn recycle(&self, files: &[PathBuf]) -> Result<(), String>;
    /// Take the last one of this path back out of the Recycle Bin.
    fn restore(&self, file: &Path) -> Result<(), String>;
    /// As a double click would.
    fn open(&self, file: &Path) -> Result<(), String>;
    /// Show it in its folder.
    fn show(&self, file: &Path) -> Result<(), String>;
    fn zip(&self, files: &[PathBuf], to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String>;
    fn unzip(&self, file: &Path, to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String>;
}

pub trait System: Send + Sync {
    fn name(&self) -> &'static str;
    /// How a person sets a variable in their own shell, in words they can
    /// copy. The default is the Unix way.
    fn set_variable(&self, name: &str, value: &str) -> String {
        format!("export {name}={value}")
    }

    /// What is possible here, right now.
    fn abilities(&self) -> Abilities;

    /// Time since some fixed moment.
    fn now(&self) -> Duration;
    fn sleep(&self, time: Duration);

    /// Always in the same order while the monitors do not change.
    fn monitors(&self) -> Result<Vec<Monitor>, String>;
    /// A picture of one monitor, without Mikuda's own windows.
    fn capture(&self, monitor: &Monitor) -> Result<Picture, String>;
    fn front(&self) -> Option<Front>;
    fn pointer(&self) -> (i32, i32);
    /// Send one event, marked as ours.
    fn send(&self, input: Input) -> Result<(), String>;

    /// Start watching the user. Returns only once the watchers really run.
    fn watch(&self, inbox: Inbox) -> Result<(), String>;
    /// False when a watcher stopped or fell behind.
    fn watching(&self) -> bool;
    /// Whether any key or mouse button is down. Never says which.
    fn hands_down(&self) -> bool;
    /// From and until when a real Tab, pressed alone, answers a question:
    /// the app in front does not get it then. `None` ends that. False where
    /// Tab cannot be watched and kept from the app.
    fn watch_tab(&self, _when: Option<(Duration, Duration)>) -> bool {
        false
    }

    /// The real name of what is at a place, if the system knows it quickly.
    fn name_at(&self, x: i32, y: i32) -> Option<String>;

    fn windows(&self) -> Vec<OpenWindow>;
    /// False if it could not be done.
    fn window(&self, action: WindowAction, id: &str) -> bool;
    fn open(&self, launch: &Launch) -> Result<(), String>;

    /// Make Mikuda's windows. Screen recorders see them; with `hidden`,
    /// Mikuda's own pictures do not.
    fn stage(&self, _hidden: bool) -> Result<Box<dyn Stage>, String> {
        Err("Mikuda has no window on this system yet.".into())
    }
    /// Clicks on Mikuda since the last time this was asked.
    fn touches(&self) -> Vec<Touch> {
        Vec::new()
    }
    /// The part of a monitor that the taskbar does not cover.
    fn free_area(&self, monitor: &Monitor) -> Rect {
        monitor.area
    }
    /// Where the thing at a place is, if the system knows it quickly.
    fn area_at(&self, _x: i32, _y: i32) -> Option<Rect> {
        None
    }
    /// What is in a window, as text, if the system can say it quickly. Only
    /// what is shown, at most a few hundred.
    fn things(&self, _window: &Front) -> Option<Vec<Thing>> {
        None
    }
    /// The system's own font.
    fn font(&self) -> Option<&'static str> {
        None
    }
    /// False when the user asked for no animations.
    fn animations(&self) -> bool {
        true
    }
    /// Put text on the clipboard.
    fn copy(&self, _text: &str) -> Result<(), String> {
        Err("Pasting is not built on this system yet.".into())
    }
    /// End this program together with Mikuda, even if Mikuda is killed.
    fn keep_with_us(&self, _child: &Child) {}
    /// Open the microphone, until what this returns is dropped. Returns at
    /// once; a problem arrives as `Gone`.
    fn microphone(&self, _out: SyncSender<Caught>) -> Option<Box<dyn Send>> {
        None
    }
    fn speaker(&self) -> Option<Arc<dyn Speaker>> {
        None
    }
    /// Send `true` when the talk key goes down and `false` when it is let go.
    fn talk_key(&self, _key: TalkKey, _out: Sender<bool>) -> Result<(), String> {
        Err("A talk key is not built on this system yet.".into())
    }
    /// The talk key until the user chooses another one.
    fn usual_talk_key(&self) -> &'static str {
        "ctrl+space"
    }
    /// Whisper's program, where it comes with Mikuda. None where it is
    /// downloaded with the voice files.
    fn ears(&self) -> Option<PathBuf> {
        None
    }
    /// How many cores are worth using for one heavy job.
    fn quick_cores(&self) -> usize {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    }
    /// Whether answers can be spoken here.
    fn speaks(&self) -> bool {
        false
    }
    /// Be the voice process: text in, sound out, until the input ends.
    fn voice_process(&self, _folder: &Path) -> Result<(), String> {
        Err("The voice is not built on this system yet.".into())
    }
    /// Whether voices can be told apart here.
    fn knows_voices(&self) -> bool {
        false
    }
    /// Be the Voice ID process: sound in, numbers out, until the input ends.
    fn who_process(&self, _folder: &Path) -> Result<(), String> {
        Err("Voice ID is not built on this system yet.".into())
    }
    /// Make something that only this user's account here can read again.
    fn seal(&self, _plain: &[u8]) -> Result<Vec<u8>, String> {
        Err("Nothing can be locked on this system yet.".into())
    }
    fn unseal(&self, _sealed: &[u8]) -> Result<Vec<u8>, String> {
        Err("Nothing can be unlocked on this system yet.".into())
    }
    /// Whether this start came from the app's icon, with no command.
    fn opened_as_app(&self) -> bool {
        false
    }
    /// Where Mikuda keeps big things, such as llama.cpp.
    fn big_folder(&self) -> Option<PathBuf> {
        None
    }
    /// Take these files, by their names inside it, out of an archive.
    fn unpack(&self, _archive: &Path, _names: &[String], _into: &Path) -> Result<(), String> {
        Err("Unpacking is not built on this system yet.".into())
    }
    /// Where Mikuda keeps its own small files.
    fn data_folder(&self) -> Option<PathBuf> {
        None
    }
    /// Folders a job may never work in, nor in anything inside them: the
    /// system's own, and where programs and their settings live.
    fn guarded_folders(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    /// Apps in the Start menu, by their name in small letters. Slow.
    fn apps(&self) -> Vec<(String, Launch)> {
        Vec::new()
    }
    /// The key for copy, paste and the like.
    fn main_key(&self) -> &'static str {
        "ctrl"
    }
    /// Whether this window is Mikuda's own app window.
    fn is_ours(&self, _front: &Front) -> bool {
        false
    }
    /// `None` where file actions are not built.
    fn files(&self) -> Option<&dyn Files> {
        None
    }
    /// Seconds since midnight, here.
    fn local_time(&self) -> Option<u32> {
        None
    }
    /// The seconds since 1970, from the calendar. It goes on while the
    /// computer sleeps.
    fn calendar(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_secs())
    }
    /// A short sound, for a timer.
    fn beep(&self) {}
    /// Be the only Mikuda. `None` if one runs already; with `close` it is
    /// asked to close.
    fn only_one(&self, _close: bool) -> Option<CloseAsked> {
        Some(Box::new(|| false))
    }
    /// Bring the window of the Mikuda that runs already to the front. False
    /// if it has none.
    fn show_running(&self) -> bool {
        false
    }
    /// Open the app window at the first address; `quick` is the quick
    /// panel's. True when it is Mikuda's own window with a tray icon,
    /// which stays until [`Shown::Gone`]; false when it is a browser window,
    /// which the user may close.
    fn app_window(
        &self,
        _first: &str,
        _quick: &str,
        _shell: Sender<Shell>,
    ) -> Result<bool, String> {
        Err("The app window is not built on this system yet.".into())
    }
    /// Show or end Mikuda's own window.
    fn show_window(&self, _which: Shown) {}
    /// Whether there is a microphone and speakers. Opens neither.
    fn sound_devices(&self) -> (bool, bool) {
        (false, false)
    }
    /// A key from the system's own safe store, by name. Never logged.
    fn secret(&self, _name: &str) -> Option<String> {
        None
    }
    /// Keep a key there, or remove it with None.
    fn keep_secret(&self, _name: &str, _value: Option<&str>) -> Result<(), String> {
        Err("Keys cannot be kept on this system yet.".into())
    }
    /// Whether Mikuda starts when the user signs in. None where that cannot
    /// be chosen yet.
    fn starts_with_system(&self) -> Option<bool> {
        None
    }
    fn start_with_system(&self, _on: bool) -> Result<(), String> {
        Err("Starting by itself is not built on this system yet.".into())
    }
    /// Whether the system lets Mikuda use the microphone. None when it
    /// cannot tell.
    fn microphone_allowed(&self) -> Option<bool> {
        None
    }
    fn open_microphone_settings(&self) -> Result<(), String> {
        Err("There is no microphone settings page to open here.".into())
    }
    /// Whether the system lets Mikuda see the user's own keys and mouse.
    /// None where nothing needs allowing, or it cannot tell.
    fn input_allowed(&self) -> Option<bool> {
        None
    }
    fn open_input_settings(&self) -> Result<(), String> {
        Err("There is no such settings page to open here.".into())
    }
    /// Tell Chrome which program helps Mikuda's add-on, from this file.
    fn add_browser_helper(&self, _name: &str, _file: &Path) -> Result<(), String> {
        Err("Background is not built on this system yet.".into())
    }
    /// Start Chrome with no window, so the add-on runs. Nothing happens when
    /// it runs already.
    fn start_browser(&self) -> Result<(), String> {
        Err("Background is not built on this system yet.".into())
    }
}
/// What the tray icon and the window ask of Mikuda.
/// Only Windows has the tray icon yet.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Stop,
    Quit,
}

/// Which of Mikuda's own windows to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Quick,
    /// Mikuda closes: the windows and the tray icon go.
    Gone,
}

/// Everything is "no" until it is built and tested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Abilities {
    pub see: bool,
    pub control: bool,
    /// Notice the user's own mouse and keys. Without this, never control.
    pub watch_user: bool,
    /// Work in Mikuda's own Chrome window, through its add-on.
    pub browse: bool,
}

impl Abilities {
    /// For the systems that are not tried yet, and for tests.
    #[cfg_attr(windows, allow(dead_code))]
    pub const NONE: Self = Self {
        see: false,
        control: false,
        watch_user: false,
        browse: false,
    };

    /// Whether Mikuda may move the mouse or type.
    pub fn may_act(self) -> bool {
        self.see && self.control && self.watch_user
    }

    pub fn in_words(self) -> &'static str {
        if self.may_act() {
            "It can see and control the screen."
        } else if self.see {
            "It can see the screen but cannot control it."
        } else {
            "It cannot see or control the screen yet."
        }
    }
}

/// The same, to hand to the guard.
pub fn shared() -> Arc<dyn System> {
    Arc::new(Current)
}

/// The system this program was built for.
pub fn current() -> &'static dyn System {
    &Current
}

/// A link to a folder, for tests. False where the system does not let one be
/// made.
#[cfg(all(test, windows))]
pub fn link_for_test(to: &Path, at: &Path) -> bool {
    std::os::windows::fs::symlink_dir(to, at).is_ok()
}

#[cfg(all(test, unix))]
pub fn link_for_test(to: &Path, at: &Path) -> bool {
    std::os::unix::fs::symlink(to, at).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn never_acts_without_watching_the_user() {
        let blind = Abilities {
            see: true,
            control: true,
            watch_user: false,
            browse: true,
        };
        assert!(!blind.may_act());
    }

    #[test]
    fn only_this_folder_asks_which_system_it_is() {
        fn look(folder: &Path, found: &mut Vec<String>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    if path.file_name().unwrap() != "system" {
                        look(&path, found);
                    }
                    continue;
                }
                let code = fs::read_to_string(&path).unwrap();
                let asks = ["cfg(windows", "cfg(unix", "target_os", "target_family"];
                if asks.iter().any(|ask| code.contains(ask)) {
                    found.push(path.display().to_string());
                }
            }
        }

        let mut found = Vec::new();
        look(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.is_empty(), "move this behind src/system: {found:?}");
    }
}
#[cfg(test)]
mod launch_tests {
    use super::Launch;

    #[test]
    fn only_real_websites_and_app_names() {
        for good in ["https://example.com/a?b=1", "http://localhost:3000"] {
            assert!(Launch::Website(good.into()).check().is_ok(), "{good}");
        }
        for bad in [
            "file:///C:/x",
            "javascript:alert(1)",
            "https://",
            "https://word",
            "https://bank.com@evil.com",
            "https://a.com b",
        ] {
            assert!(Launch::Website(bad.into()).check().is_err(), "{bad}");
        }
        assert!(Launch::App("notepad".into()).check().is_ok());
        for bad in ["", "-x", "C:\\a.exe", "../a", "note\npad", " notepad"] {
            assert!(Launch::App(bad.into()).check().is_err(), "{bad:?}");
            assert!(Launch::Entry(bad.into()).check().is_err(), "{bad:?}");
        }
        assert!(
            Launch::Entry("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into())
                .check()
                .is_ok()
        );
    }
}
