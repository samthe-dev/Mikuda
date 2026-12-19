//! The small desktop things: the font, animations, the time of day, a
//! beep, starting with the system, and the app window in a browser.

use std::{
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

use super::Linux;
use crate::system::System;

/// The desktop's own sans font, asked from fontconfig once. Words are
/// written in it, so they look like the rest of the desktop.
pub fn font() -> Option<&'static str> {
    static FONT: OnceLock<Option<&'static str>> = OnceLock::new();
    *FONT.get_or_init(|| {
        let out = Command::new("/usr/bin/fc-match")
            .args(["-f", "%{family}", "sans"])
            .output()
            .ok()?;
        let family = String::from_utf8_lossy(&out.stdout);
        let family = family.split(',').next()?.trim().to_string();
        (!family.is_empty()).then(|| &*Box::leak(family.into_boxed_str()))
    })
}

/// Whether the desktop animates. Cinnamon and GNOME keep the answer in
/// gsettings; without an answer, yes.
pub fn animations() -> bool {
    for schema in [
        "org.cinnamon.desktop.interface",
        "org.gnome.desktop.interface",
    ] {
        if let Ok(out) = Command::new("/usr/bin/gsettings")
            .args(["get", schema, "enable-animations"])
            .output()
            && out.status.success()
        {
            return String::from_utf8_lossy(&out.stdout).trim() != "false";
        }
    }
    true
}

/// Seconds since midnight, here.
pub fn local_time() -> Option<u32> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as libc::time_t;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are ours and live through the call.
    let done = unsafe { libc::localtime_r(&now, &mut parts) };
    if done.is_null() {
        return None;
    }
    Some((parts.tm_hour * 3600 + parts.tm_min * 60 + parts.tm_sec) as u32)
}

/// A short sound, for a timer: the X server's own bell.
pub fn beep() {
    if let Ok((conn, _)) = super::session::connect() {
        use x11rb::{connection::Connection as _, protocol::xproto::ConnectionExt as _};
        let _ = conn.bell(0);
        let _ = conn.flush();
    }
}

/// From the app's icon: no terminal, and a desktop to show on.
pub fn opened_as_app() -> bool {
    !std::io::stdin().is_terminal() && std::env::var_os("DISPLAY").is_some()
}

fn autostart_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".config")))?;
    Some(base.join("autostart/mikuda.desktop"))
}

pub fn starts_with_system() -> Option<bool> {
    Some(autostart_file().is_some_and(|file| file.is_file()))
}

pub fn start_with_system(on: bool) -> Result<(), String> {
    let file = autostart_file().ok_or("I cannot find where autostart lives.")?;
    if !on {
        return match std::fs::remove_file(&file) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("I could not turn autostart off.".into()),
        };
    }
    let exe = std::env::current_exe().map_err(|_| "I cannot find my own program.")?;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(|_| "I could not write the autostart file.")?;
    }
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Mikuda\nExec=\"{}\" start\nX-GNOME-Autostart-enabled=true\n",
        exe.display()
    );
    std::fs::write(&file, entry).map_err(|_| "I could not write the autostart file.".into())
}

const BROWSERS: [&str; 6] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "microsoft-edge",
];

fn browser() -> Option<PathBuf> {
    BROWSERS.iter().find_map(|name| {
        ["/usr/bin", "/usr/local/bin", "/snap/bin"]
            .iter()
            .map(|folder| Path::new(folder).join(name))
            .find(|file| file.is_file())
    })
}

/// The app window: Chrome or Chromium without an address bar, with a
/// profile of its own, so nothing from the user's browser can look into
/// it. Without either, the user's own browser. Always a browser window.
pub fn app_window(first: &str) -> Result<bool, String> {
    match browser() {
        Some(browser) => {
            let profile = Linux
                .big_folder()
                .ok_or("I have no place for my window's files.")?
                .join("window");
            Command::new(browser)
                .arg(format!("--app={first}"))
                .arg(format!("--user-data-dir={}", profile.display()))
                .args([
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--hide-crash-restore-bubble",
                    "--disable-extensions",
                    "--disable-sync",
                    "--disable-background-networking",
                    "--disable-background-timer-throttling",
                    "--disable-renderer-backgrounding",
                    "--window-size=1080,760",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "No browser opened my window.")?;
        }
        None => {
            let opened = Command::new("/usr/bin/xdg-open")
                .arg(first)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok();
            if !opened {
                return Err("No browser opened my window.".into());
            }
        }
    }
    Ok(false)
}
