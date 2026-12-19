//! Windows. Everything works in real pixels.

mod app_window;
mod bin;
mod browser;
mod files;
mod input;
mod job;
mod names;
mod native_window;
mod open;
mod open_windows;
mod screen;
mod seal;
mod setup;
mod single;
mod sound;
mod stage;
mod talk_key;
mod things;
mod unpack;
mod watch;

use std::{
    env,
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc, OnceLock,
        mpsc::{Sender, SyncSender},
    },
    time::{Duration, Instant},
};

use windows_sys::Win32::UI::{
    HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
    WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW},
};

use super::{
    Abilities, Caught, CloseAsked, Files, Front, Launch, OpenWindow, Shell, Shown, Speaker, Stage,
    System, Thing, Touch, WindowAction,
};
use crate::{
    guard::Inbox,
    input::Input,
    screen::{Monitor, Picture, Rect},
    voice::settings::TalkKey,
};

/// Our private mark on everything we send: "MKDA".
const MARK: usize = 0x4D4B_4441;

/// Turn on real pixels for the thread that is about to need them.
fn real_pixels() {
    // SAFETY: changes only the calling thread.
    unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub struct Windows;

impl System for Windows {
    fn name(&self) -> &'static str {
        "Windows"
    }

    fn set_variable(&self, name: &str, value: &str) -> String {
        format!("set {name}={value}")
    }

    /// Tried on the user's real computer on 2026-12-18 (live tests 3 to 9):
    /// watching, pictures, typing, taking over, Esc twice and Confirm.
    fn abilities(&self) -> Abilities {
        Abilities {
            see: true,
            control: true,
            watch_user: true,
            browse: true,
        }
    }

    fn now(&self) -> Duration {
        static START: OnceLock<Instant> = OnceLock::new();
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
        names::at(x, y)
    }

    fn windows(&self) -> Vec<OpenWindow> {
        open_windows::list()
    }

    fn window(&self, action: WindowAction, id: &str) -> bool {
        open_windows::act(action, id)
    }

    fn open(&self, launch: &Launch) -> Result<(), String> {
        open::open(launch)
    }

    fn stage(&self, hidden: bool) -> Result<Box<dyn Stage>, String> {
        stage::make(hidden)
    }

    fn touches(&self) -> Vec<Touch> {
        watch::touches()
    }

    fn free_area(&self, monitor: &Monitor) -> Rect {
        screen::free_area(monitor)
    }

    fn area_at(&self, x: i32, y: i32) -> Option<Rect> {
        names::area(x, y)
    }

    fn things(&self, window: &Front) -> Option<Vec<Thing>> {
        things::in_window(&window.id)
    }

    fn font(&self) -> Option<&'static str> {
        Some("Segoe UI")
    }

    fn animations(&self) -> bool {
        let mut on: i32 = 1;
        // SAFETY: this question fills one owned whole number.
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
        on != 0
    }

    fn copy(&self, text: &str) -> Result<(), String> {
        stage::copy(text)
    }

    fn keep_with_us(&self, child: &Child) {
        job::add(child);
    }

    fn microphone(&self, out: SyncSender<Caught>) -> Option<Box<dyn Send>> {
        Some(sound::microphone(out))
    }

    fn speaker(&self) -> Option<Arc<dyn Speaker>> {
        Some(sound::speaker())
    }

    fn talk_key(&self, key: TalkKey, out: Sender<bool>) -> Result<(), String> {
        talk_key::watch(key, out)
    }

    fn voice_process(&self, folder: &Path) -> Result<(), String> {
        super::voice_process::serve(folder)
    }

    fn speaks(&self) -> bool {
        true
    }

    fn knows_voices(&self) -> bool {
        true
    }

    fn who_process(&self, folder: &Path) -> Result<(), String> {
        super::who_process::serve(folder)
    }

    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
        seal::seal(plain)
    }

    fn unseal(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
        seal::unseal(sealed)
    }

    fn big_folder(&self) -> Option<PathBuf> {
        Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Mikuda"))
    }

    fn unpack(&self, archive: &Path, names: &[String], into: &Path) -> Result<(), String> {
        unpack::unpack(archive, names, into)
    }

    fn data_folder(&self) -> Option<PathBuf> {
        Some(PathBuf::from(env::var_os("APPDATA")?).join("Mikuda"))
    }

    fn guarded_folders(&self) -> Vec<PathBuf> {
        [
            "SystemRoot",
            "windir",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramW6432",
            "ProgramData",
            "APPDATA",
            "LOCALAPPDATA",
        ]
        .iter()
        .filter_map(env::var_os)
        .map(PathBuf::from)
        .collect()
    }

    fn apps(&self) -> Vec<(String, Launch)> {
        files::apps()
    }

    fn is_ours(&self, front: &Front) -> bool {
        front
            .id
            .parse::<usize>()
            .is_ok_and(|window| open_windows::ours(window as _))
    }

    fn files(&self) -> Option<&dyn Files> {
        Some(&files::Explorer)
    }

    fn local_time(&self) -> Option<u32> {
        let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
        // SAFETY: fills the structure passed to it.
        unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
        Some(u32::from(now.wHour) * 3600 + u32::from(now.wMinute) * 60 + u32::from(now.wSecond))
    }

    fn beep(&self) {
        use windows_sys::Win32::{
            System::Diagnostics::Debug::MessageBeep, UI::WindowsAndMessaging::MB_ICONASTERISK,
        };
        // SAFETY: a plain call.
        unsafe { MessageBeep(MB_ICONASTERISK) };
    }

    fn only_one(&self, close: bool) -> Option<CloseAsked> {
        single::claim(close)
    }

    fn show_running(&self) -> bool {
        native_window::show_running()
    }

    fn app_window(&self, first: &str, quick: &str, shell: Sender<Shell>) -> Result<bool, String> {
        app_window::open(first, quick, shell)
    }

    fn show_window(&self, which: Shown) {
        native_window::show(which);
    }

    fn sound_devices(&self) -> (bool, bool) {
        sound::devices()
    }

    fn secret(&self, name: &str) -> Option<String> {
        setup::secret(name)
    }

    fn keep_secret(&self, name: &str, value: Option<&str>) -> Result<(), String> {
        setup::keep_secret(name, value)
    }

    fn starts_with_system(&self) -> Option<bool> {
        Some(setup::starts_with_windows())
    }

    fn start_with_system(&self, on: bool) -> Result<(), String> {
        setup::start_with_windows(on)
    }

    fn microphone_allowed(&self) -> Option<bool> {
        setup::microphone_allowed()
    }

    fn open_microphone_settings(&self) -> Result<(), String> {
        setup::open_microphone_settings()
    }

    fn add_browser_helper(&self, name: &str, file: &Path) -> Result<(), String> {
        browser::add_helper(name, file)
    }

    fn start_browser(&self) -> Result<(), String> {
        browser::start()
    }
}
