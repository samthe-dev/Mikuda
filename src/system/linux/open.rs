//! Opening websites and apps. Nothing goes through a command line: an
//! app's own entry says what to run, and it is run as words, never as a
//! sentence a shell could read more into.

use std::{
    collections::HashSet,
    env, fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::system::Launch;

struct Entry {
    /// The file's name without .desktop: "google-chrome", "org.gimp.GIMP".
    id: String,
    name: String,
    exec: String,
    terminal: bool,
}

fn folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(home) = env::home_dir() {
        folders.push(home.join(".local/share/applications"));
        folders.push(home.join(".local/share/flatpak/exports/share/applications"));
    }
    if let Some(data) = env::var_os("XDG_DATA_HOME") {
        folders.push(PathBuf::from(data).join("applications"));
    }
    let dirs = env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for dir in dirs.split(':').filter(|dir| !dir.is_empty()) {
        folders.push(Path::new(dir).join("applications"));
    }
    folders.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    folders.push(PathBuf::from("/var/lib/snapd/desktop/applications"));
    folders
}

fn read_entry(path: &Path) -> Option<Entry> {
    let words = fs::read_to_string(path).ok()?;
    let mut inside = false;
    let (mut name, mut exec, mut terminal, mut shown) = (None, None, false, true);
    for line in words.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
            continue;
        }
        if !inside {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key.trim() {
            "Type" if value.trim() != "Application" => return None,
            "Name" => name = Some(value.trim().to_string()),
            "Exec" => exec = Some(value.trim().to_string()),
            "Terminal" => terminal = value.trim() == "true",
            "NoDisplay" | "Hidden" if value.trim() == "true" => shown = false,
            _ => {}
        }
    }
    if !shown {
        return None;
    }
    Some(Entry {
        id: path.file_stem()?.to_string_lossy().into_owned(),
        name: name?,
        exec: exec?,
        terminal,
    })
}

fn entries() -> Vec<Entry> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for folder in folders() {
        let Ok(list) = fs::read_dir(&folder) else {
            continue;
        };
        for file in list.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|kind| kind != "desktop") {
                continue;
            }
            // The user's own entry wins over the system's one of the same id.
            let Some(id) = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
            else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            if let Some(entry) = read_entry(&path) {
                found.push(entry);
            }
        }
    }
    found
}

/// Every app the menus would show, by the name the user would say.
pub fn apps() -> Vec<(String, Launch)> {
    let mut apps: Vec<(String, Launch)> = entries()
        .into_iter()
        .map(|entry| (entry.name.to_lowercase(), Launch::Entry(entry.id)))
        .collect();
    apps.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.target().cmp(b.1.target())));
    apps.dedup();
    apps
}

/// An Exec line as words. Quotes hold words together; the % codes that
/// stand for files and addresses are dropped, since Mikuda opens the app
/// itself, with nothing in its hands.
fn words(exec: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut chars = exec.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            ' ' | '\t' if !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(ch),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
        .into_iter()
        .filter_map(|word| match word.as_str() {
            "%f" | "%F" | "%u" | "%U" | "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v"
            | "%m" => None,
            _ => Some(word.replace("%%", "%")),
        })
        .collect()
}

fn run(words: &[String]) -> Result<(), String> {
    let Some((program, args)) = words.split_first() else {
        return Err("That app does not say how to start it.".into());
    };
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
        .map_err(|_| format!("{program} could not be started."))
}

fn open_entry(entry: &Entry) -> Result<(), String> {
    let mut words = words(&entry.exec);
    if entry.terminal {
        // A terminal app needs a terminal to live in.
        let mut wrapped = vec!["x-terminal-emulator".to_string(), "-e".to_string()];
        wrapped.append(&mut words);
        words = wrapped;
    }
    run(&words)
}

pub fn open(launch: &Launch) -> Result<(), String> {
    launch.check()?;
    match launch {
        Launch::Website(address) => run(&["xdg-open".to_string(), address.clone()])
            .or_else(|_| run(&["gio".to_string(), "open".to_string(), address.clone()]))
            .map_err(|_| "No browser could be opened.".to_string()),
        Launch::App(name) => {
            let wanted = name.to_lowercase();
            let entry = entries()
                .into_iter()
                .find(|entry| {
                    entry.name.to_lowercase() == wanted || entry.id.to_lowercase() == wanted
                })
                .ok_or("I found no app with that name.")?;
            open_entry(&entry)
        }
        // Checked: no path, no option, no quotes. It is a menu entry's id.
        Launch::Entry(id) => {
            let entry = entries()
                .into_iter()
                .find(|entry| &entry.id == id)
                .ok_or("I found no app with that name.")?;
            open_entry(&entry)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_lines_become_words_without_the_codes() {
        assert_eq!(words("firefox %u"), ["firefox"]);
        assert_eq!(
            words("/usr/bin/code --new-window %F"),
            ["/usr/bin/code", "--new-window"]
        );
        assert_eq!(
            words("env FOO=bar \"my app\" --name=\"a b\" %%"),
            ["env", "FOO=bar", "my app", "--name=a b", "%"]
        );
    }

    #[test]
    fn entries_need_a_name_and_a_way_to_start() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("probe.desktop");
        fs::write(
            &file,
            "[Desktop Entry]\nType=Application\nName=Probe App\nExec=probe --flag %u\n",
        )
        .unwrap();
        let entry = read_entry(&file).unwrap();
        assert_eq!(entry.id, "probe");
        assert_eq!(entry.name, "Probe App");
        assert!(!entry.terminal);

        fs::write(
            &file,
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=hidden\nNoDisplay=true\n",
        )
        .unwrap();
        assert!(read_entry(&file).is_none());
    }
}
