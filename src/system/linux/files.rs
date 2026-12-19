//! The user's files, for the direct actions. Nothing here ever replaces
//! a file. Recycled files go to the freedesktop trash, where the file
//! manager shows them and they can be taken back out.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

use crate::system::{Files, Place};

pub struct Desktop;

static FILES: Desktop = Desktop;

pub fn files() -> &'static dyn Files {
    &FILES
}

fn home() -> Option<PathBuf> {
    std::env::home_dir()
}

/// The user's own folders, as `user-dirs.dirs` names them.
fn user_dir(key: &str, fallback: &str) -> Option<PathBuf> {
    let home = home()?;
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    if let Ok(text) = fs::read_to_string(config.join("user-dirs.dirs")) {
        for line in text.lines() {
            let Some((name, value)) = line.trim().split_once('=') else {
                continue;
            };
            if name == key {
                let value = value.trim().trim_matches('"');
                let path = value
                    .strip_prefix("$HOME/")
                    .map(|rest| home.join(rest))
                    .unwrap_or_else(|| PathBuf::from(value));
                if path.is_absolute() {
                    return Some(path);
                }
            }
        }
    }
    Some(home.join(fallback))
}

fn trash_home() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(home()?.join(".local/share")))?;
    Some(base.join("Trash"))
}

/// A name in the trash that nothing else is using.
fn free_name(folder: &Path, name: &str) -> String {
    if !folder.join(name).exists() {
        return name.to_string();
    }
    for count in 1.. {
        let candidate = format!("{name}.{count}");
        if !folder.join(&candidate).exists() {
            return candidate;
        }
    }
    unreachable!()
}

fn deletion_date() -> String {
    // Local time, as the trash specification asks: 2026-12-19T18:40:00.
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs()) as libc::time_t;
    let mut parts: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are ours and live through the call.
    if unsafe { libc::localtime_r(&now, &mut parts) }.is_null() {
        return "1970-01-01T00:00:00".into();
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        parts.tm_year + 1900,
        parts.tm_mon + 1,
        parts.tm_mday,
        parts.tm_hour,
        parts.tm_min,
        parts.tm_sec
    )
}

/// Percent-encode a path for a .trashinfo file.
fn encoded(path: &Path) -> String {
    let mut out = String::new();
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn decoded(text: &str) -> PathBuf {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%'
            && at + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&text[at + 1..at + 3], 16)
        {
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

impl Files for Desktop {
    fn selected(&self, _window: Option<&str>) -> Result<Vec<PathBuf>, String> {
        // Nemo and Nautilus do not tell other programs what is selected.
        Err("I cannot read what is selected in the file manager on Linux yet. Name the files instead.".into())
    }

    fn place(&self, place: Place) -> Result<PathBuf, String> {
        let (key, fallback) = match place {
            Place::Desktop => ("XDG_DESKTOP_DIR", "Desktop"),
            Place::Documents => ("XDG_DOCUMENTS_DIR", "Documents"),
            Place::Downloads => ("XDG_DOWNLOAD_DIR", "Downloads"),
            Place::Pictures => ("XDG_PICTURES_DIR", "Pictures"),
            Place::Music => ("XDG_MUSIC_DIR", "Music"),
            Place::Videos => ("XDG_VIDEOS_DIR", "Videos"),
        };
        let path = user_dir(key, fallback).ok_or("I cannot find that folder.")?;
        if path.is_dir() {
            Ok(path)
        } else {
            Err("I cannot find that folder.".into())
        }
    }

    fn move_one(&self, from: &Path, to: &Path) -> io::Result<()> {
        if to.exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "something is there already",
            ));
        }
        match fs::rename(from, to) {
            Ok(()) => Ok(()),
            Err(_) => {
                // Another filesystem: copy, then let the first one go.
                if from.is_dir() {
                    copy_folder(from, to)?;
                    fs::remove_dir_all(from)
                } else {
                    let mut source = fs::File::open(from)?;
                    let mut target = fs::File::create_new(to)?;
                    io::copy(&mut source, &mut target)?;
                    target.flush()?;
                    drop(target);
                    fs::remove_file(from)
                }
            }
        }
    }

    fn recycle(&self, files: &[PathBuf]) -> Result<(), String> {
        if files.is_empty() {
            return Err("There is nothing to recycle.".into());
        }
        let trash = trash_home().ok_or("I cannot find the trash.")?;
        let kept = trash.join("files");
        let notes = trash.join("info");
        fs::create_dir_all(&kept).map_err(|_| "I cannot open the trash.")?;
        fs::create_dir_all(&notes).map_err(|_| "I cannot open the trash.")?;
        for file in files {
            if !file.is_absolute() {
                return Err("Only full paths can be recycled.".into());
            }
            let name = file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .ok_or("Only full paths can be recycled.")?;
            let kept_name = free_name(&kept, &name);
            let note = format!(
                "[Trash Info]\nPath={}\nDeletionDate={}\n",
                encoded(file),
                deletion_date()
            );
            fs::write(notes.join(format!("{kept_name}.trashinfo")), note)
                .map_err(|_| "I cannot write to the trash.")?;
            if self.move_one(file, &kept.join(&kept_name)).is_err() {
                let _ = fs::remove_file(notes.join(format!("{kept_name}.trashinfo")));
                return Err("I could not move everything to the trash.".into());
            }
        }
        Ok(())
    }

    fn restore(&self, file: &Path) -> Result<(), String> {
        let trash = trash_home().ok_or("I cannot find the trash.")?;
        let notes = trash.join("info");
        let mut newest: Option<(SystemTime, PathBuf)> = None;
        for entry in fs::read_dir(&notes).map_err(|_| "The trash is empty.")? {
            let entry = entry.map_err(|_| "The trash could not be read.")?;
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            let was = text
                .lines()
                .find_map(|line| line.strip_prefix("Path="))
                .map(decoded);
            if was.as_deref() == Some(file) {
                let when = entry
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                let kept_name = entry
                    .file_name()
                    .to_string_lossy()
                    .trim_end_matches(".trashinfo")
                    .to_string();
                if newest.as_ref().is_none_or(|(at, _)| when >= *at) {
                    newest = Some((when, trash.join("files").join(kept_name)));
                }
            }
        }
        let (_, kept) = newest.ok_or("That is not in the trash.")?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(|_| "Its folder could not be made again.")?;
        }
        self.move_one(&kept, file)
            .map_err(|_| "I could not take that out of the trash.".to_string())?;
        let note = notes.join(format!(
            "{}.trashinfo",
            kept.file_name().unwrap_or_default().to_string_lossy()
        ));
        let _ = fs::remove_file(note);
        Ok(())
    }

    fn open(&self, file: &Path) -> Result<(), String> {
        Command::new("/usr/bin/xdg-open")
            .arg(file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(drop)
            .map_err(|_| "Linux could not open that.".into())
    }

    fn show(&self, file: &Path) -> Result<(), String> {
        // The file manager's own way, so the file is selected in its folder.
        let uri = format!("file://{}", encoded(file));
        let shown = zbus::blocking::Connection::session().ok().and_then(|conn| {
            zbus::blocking::Proxy::new(
                &conn,
                "org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1",
            )
            .ok()?
            .call::<_, _, ()>("ShowItems", &(vec![uri], ""))
            .ok()
        });
        if shown.is_some() {
            return Ok(());
        }
        let folder = file.parent().unwrap_or(file);
        self.open(folder)
    }

    fn zip(&self, files: &[PathBuf], to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String> {
        let mut command = Command::new("/usr/bin/zip");
        command.arg("-q").arg("-r").arg(to).args(files);
        let done = run(command, stop);
        if done.is_err() {
            let _ = fs::remove_file(to);
        }
        done
    }

    fn unzip(&self, file: &Path, to: &Path, stop: &dyn Fn() -> bool) -> Result<(), String> {
        // Nothing may land outside the folder.
        let list = Command::new("/usr/bin/unzip")
            .args(["-Z1"])
            .arg(file)
            .output()
            .map_err(|_| "I could not read that archive.")?;
        if !list.status.success() {
            return Err("I could not read that archive.".into());
        }
        for name in String::from_utf8_lossy(&list.stdout).lines() {
            let path = Path::new(name);
            if path.is_absolute()
                || path
                    .components()
                    .any(|part| part == std::path::Component::ParentDir)
            {
                return Err("That archive holds a file that would land outside the folder.".into());
            }
        }
        fs::create_dir_all(to).map_err(|_| "I could not make the folder.")?;
        let mut command = Command::new("/usr/bin/unzip");
        // -n: never replace a file that is there.
        command.arg("-q").arg("-n").arg(file).arg("-d").arg(to);
        run(command, stop)
    }
}

fn copy_folder(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn run(mut command: Command, stop: &dyn Fn() -> bool) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "The zip program is not on this Linux.")?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err("That did not finish. Is the disk full?".into()),
            Ok(None) => {
                if stop() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("Stopped.".into());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return Err("That did not finish.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_paths_survive_the_round_trip() {
        let path = Path::new("/home/sijan/My Files/বাংলা note.txt");
        assert_eq!(decoded(&encoded(path)), path);
    }
}
