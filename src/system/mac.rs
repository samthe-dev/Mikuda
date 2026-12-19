//! Mac. Inside Mikuda everything is in real pixels; macOS counts in points,
//! so places are turned into points only at the last moment.

mod app_window;
mod input;
mod screen;
mod sound;
mod stage;
mod talk_key;
mod watch;

use std::{
    path::PathBuf,
    process::{Child, Command},
    sync::mpsc::{Sender, SyncSender},
    time::{Duration, Instant},
};

use super::{
    Abilities, Caught, CloseAsked, Front, Launch, OpenWindow, Shell, Stage, System, Touch,
    WindowAction, single_file,
};
use crate::{
    guard::Inbox,
    input::Input,
    screen::{Monitor, Picture},
    voice::settings::TalkKey,
};

const NOT_BUILT: &str = "That is not built on Mac yet.";

/// Our private mark on everything we send: "MKDA".
const MARK: i64 = 0x4D4B_4441;

pub struct Mac;

impl System for Mac {
    fn guarded_folders(&self) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = [
            "/System",
            "/Library",
            "/Applications",
            "/usr",
            "/bin",
            "/sbin",
            "/etc",
            "/private",
            "/var",
            "/opt",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        all.extend(std::env::home_dir().map(|home| home.join("Library")));
        all
    }

    fn name(&self) -> &'static str {
        "Mac"
    }

    /// Built, not yet tried on a real Mac: "no" until it is.
    fn abilities(&self) -> Abilities {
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

    fn touches(&self) -> Vec<Touch> {
        watch::touches()
    }

    fn name_at(&self, _: i32, _: i32) -> Option<String> {
        None
    }

    fn windows(&self) -> Vec<OpenWindow> {
        let front = screen::front().map(|front| front.id);
        screen::listed()
            .into_iter()
            .filter(|window| !window.title.is_empty())
            .map(|window| OpenWindow {
                front: front.as_deref() == Some(window.number.to_string().as_str()),
                id: window.number.to_string(),
                title: window.title,
                app: window.app,
                minimized: false,
            })
            .collect()
    }

    fn window(&self, _: WindowAction, _: &str) -> bool {
        false
    }

    fn open(&self, launch: &Launch) -> Result<(), String> {
        launch.check()?;
        // No shell: the name is one word given to `open`, never a command.
        let mut open = Command::new("/usr/bin/open");
        match launch {
            Launch::Website(address) => open.arg(address),
            Launch::App(name) => open.arg("-a").arg(name),
            Launch::Entry(_) => return Err(NOT_BUILT.into()),
        };
        match open.status() {
            Ok(status) if status.success() => Ok(()),
            _ => Err(format!("I could not open \"{}\".", launch.target())),
        }
    }

    fn keep_with_us(&self, child: &Child) {
        super::together::keep(child);
    }

    fn microphone(&self, out: SyncSender<Caught>) -> Option<Box<dyn Send>> {
        Some(sound::microphone(out))
    }

    fn sound_devices(&self) -> (bool, bool) {
        sound::devices()
    }

    fn talk_key(&self, key: TalkKey, out: Sender<bool>) -> Result<(), String> {
        talk_key::watch(key, out)
    }

    /// Ctrl+Space changes the keyboard's language on a Mac.
    fn usual_talk_key(&self) -> &'static str {
        "alt+space"
    }

    /// In the app, beside Mikuda itself. Else the one `installer/mac/whisper.sh`
    /// built, put into Mikuda's folder by hand.
    fn ears(&self) -> Option<PathBuf> {
        const NAME: &str = "whisper-server";
        std::env::current_exe()
            .ok()
            .map(|us| us.with_file_name(NAME))
            .filter(|file| file.is_file())
            .or_else(|| Some(self.big_folder()?.join("whisper").join(NAME)))
    }

    /// Apple chips also have slow cores. With those in the same job the quick
    /// ones wait for them, and a sentence took 9 s instead of 0.6 s.
    fn quick_cores(&self) -> usize {
        sound::quick_cores().unwrap_or(4)
    }

    fn microphone_allowed(&self) -> Option<bool> {
        Some(sound::permission() == sound::Permission::Yes)
    }

    fn open_microphone_settings(&self) -> Result<(), String> {
        // Until macOS has asked, Mikuda is not in the list there.
        if sound::permission() == sound::Permission::NotAsked {
            sound::ask();
            return Ok(());
        }
        // No shell: a fixed address given to `open`.
        let opened = Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
            .status();
        match opened {
            Ok(status) if status.success() => Ok(()),
            _ => Err("I could not open the microphone settings.".into()),
        }
    }

    fn input_allowed(&self) -> Option<bool> {
        Some(objc2_core_graphics::CGPreflightListenEventAccess())
    }

    fn open_input_settings(&self) -> Result<(), String> {
        // No shell: a fixed address given to `open`.
        let opened = Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
            .status();
        match opened {
            Ok(status) if status.success() => Ok(()),
            _ => Err("I could not open the Input Monitoring settings.".into()),
        }
    }

    fn stage(&self, hidden: bool) -> Result<Box<dyn Stage>, String> {
        stage::make(hidden)
    }

    fn copy(&self, text: &str) -> Result<(), String> {
        stage::copy(text)
    }

    fn data_folder(&self) -> Option<PathBuf> {
        Some(std::env::home_dir()?.join("Library/Application Support/Mikuda"))
    }

    fn big_folder(&self) -> Option<PathBuf> {
        self.data_folder()
    }

    fn only_one(&self, close: bool) -> Option<CloseAsked> {
        single_file::claim_in(&self.data_folder()?, close)
    }

    fn local_time(&self) -> Option<u32> {
        let offset = objc2_foundation::NSTimeZone::localTimeZone().secondsFromGMT();
        let here = i64::try_from(self.calendar()).ok()? + i64::try_from(offset).ok()?;
        u32::try_from(here.rem_euclid(86_400)).ok()
    }

    fn beep(&self) {
        objc2_app_kit::NSBeep();
    }

    fn font(&self) -> Option<&'static str> {
        Some("Helvetica Neue")
    }

    fn app_window(
        &self,
        first: &str,
        _quick: &str,
        _shell: std::sync::mpsc::Sender<Shell>,
    ) -> Result<bool, String> {
        app_window::open(first)
    }

    fn opened_as_app(&self) -> bool {
        std::env::current_exe()
            .is_ok_and(|file| file.to_string_lossy().contains(".app/Contents/MacOS/"))
    }

    fn main_key(&self) -> &'static str {
        "cmd"
    }
}
