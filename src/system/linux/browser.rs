//! Chrome and its kin, for Background: telling them who helps Mikuda's
//! add-on, and starting one without a window. See
//! `docs/describe/background.md`.
//!
//! On Linux a browser is told by a small file in its own folder:
//! `~/.config/google-chrome/NativeMessagingHosts/<name>.json`. Only
//! browsers that are really here are told, so no empty profile folders
//! are made for browsers the user does not have.

use std::{
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// Browsers that speak the same add-on language: program names, and the
/// folder each keeps its settings in.
const BROWSERS: [(&[&str], &str); 4] = [
    (&["google-chrome", "google-chrome-stable"], "google-chrome"),
    (&["chromium", "chromium-browser"], "chromium"),
    (&["brave-browser", "brave"], "BraveSoftware/Brave-Browser"),
    (
        &["microsoft-edge", "microsoft-edge-stable"],
        "microsoft-edge",
    ),
];

fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".config")))
}

fn program(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| {
        ["/usr/bin", "/usr/local/bin", "/snap/bin"]
            .iter()
            .map(|folder| Path::new(folder).join(name))
            .find(|file| file.is_file())
    })
}

/// Tell every browser that is here who helps the add-on. The file is
/// copied in, because that is where each browser looks for it.
pub fn add_helper(name: &str, file: &Path) -> Result<(), String> {
    let config = config_home().ok_or("I cannot find where browsers keep their settings.")?;
    let words = fs::read(file).map_err(|_| "I could not read the add-on's helper file.")?;
    let mut told = 0;
    for (names, folder) in BROWSERS {
        let settings = config.join(folder);
        if program(names).is_none() && !settings.is_dir() {
            continue;
        }
        let hosts = settings.join("NativeMessagingHosts");
        if fs::create_dir_all(&hosts).is_err() {
            continue;
        }
        let target = hosts.join(format!("{name}.json"));
        if fs::read(&target).is_ok_and(|there| there == words) || fs::write(&target, &words).is_ok()
        {
            told += 1;
        }
    }
    if told == 0 {
        return Err("Chrome is not installed, so there is nobody to tell about the add-on.".into());
    }
    Ok(())
}

/// Start a browser without a window, so the add-on can work in the
/// background. It is left to run on its own.
pub fn start() -> Result<(), String> {
    let browser = BROWSERS
        .iter()
        .find_map(|(names, _)| program(names))
        .ok_or("Chrome is not installed.")?;
    Command::new(browser)
        .arg("--no-startup-window")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|_| "Chrome did not start.".into())
}
