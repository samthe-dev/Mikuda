//! The files hearing and speaking need, fetched with one click: Whisper's
//! program, the English speech model, the voice and the Voice ID model. Each
//! comes from its own project's official page, and is used only when its size
//! and SHA-256 are right. Kokoro's archive also holds a GPL folder
//! (`espeak-ng-data`); it is never unpacked. See `docs/describe/voice.md`.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use super::{LIST, MODEL, TOKENS, VOICES, models, who::WHO_MODEL};
use crate::system::System;

/// Its name among the downloads.
pub const PACK: &str = "voice-files";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Whisper,
    Voice,
}

#[derive(Debug)]
struct Part {
    url: &'static str,
    size: u64,
    sha256: &'static str,
    place: Place,
    /// The folder inside the archive. `None`: the download is the file itself.
    inside: Option<&'static str>,
    files: &'static [&'static str],
}

const PARTS: [Part; 4] = [
    Part {
        url: crate::system::voice_pack::WHISPER_ARCHIVE.url,
        size: crate::system::voice_pack::WHISPER_ARCHIVE.size,
        sha256: crate::system::voice_pack::WHISPER_ARCHIVE.sha256,
        place: Place::Whisper,
        inside: Some(crate::system::voice_pack::WHISPER_ARCHIVE.inside),
        files: crate::system::voice_pack::WHISPER_ARCHIVE.files,
    },
    Part {
        url: crate::system::voice_pack::SHERPA_ARCHIVE.url,
        size: crate::system::voice_pack::SHERPA_ARCHIVE.size,
        sha256: crate::system::voice_pack::SHERPA_ARCHIVE.sha256,
        place: Place::Voice,
        inside: Some(crate::system::voice_pack::SHERPA_ARCHIVE.inside),
        files: crate::system::voice_pack::SHERPA_ARCHIVE.files,
    },
    Part {
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/tts-models/kokoro-multi-lang-v1_0.tar.bz2",
        size: 349_886_476,
        sha256: "60703707bc05ccd48d60e1eb723f38b07d6e474795a0b6a588d7220400e0f7a4",
        place: Place::Voice,
        inside: Some("kokoro-multi-lang-v1_0"),
        files: &[MODEL, VOICES, TOKENS, LIST, "LICENSE"],
    },
    Part {
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx",
        size: 28_281_165,
        sha256: "53cab20ba8f2eb2f6e2d89ecc18e88ef3222169b61b4419cbc13666744a4574b",
        place: Place::Voice,
        inside: None,
        files: &[WHO_MODEL],
    },
];

fn folder(system: &dyn System, place: Place) -> Option<PathBuf> {
    match place {
        Place::Whisper => super::whisper_folder(system),
        Place::Voice => super::voice_folder(system),
    }
}

/// The parts that are not whole here.
fn gone(system: &dyn System) -> Vec<&'static Part> {
    PARTS
        .iter()
        .filter(|part| match part.place {
            Place::Whisper => system.ears().is_none(),
            Place::Voice => system.speaks(),
        })
        .filter(|part| {
            folder(system, part.place)
                .is_some_and(|folder| part.files.iter().any(|file| !folder.join(file).is_file()))
        })
        .collect()
}

/// The English model, when it is the chosen one and not here.
fn english(system: &dyn System) -> Option<models::Model> {
    let model = models::chosen(system);
    (model.id == models::FIRST && !models::file(system, &model)?.is_file()).then_some(model)
}

/// How many bytes are still to be fetched. 0 when all is there, or when
/// voice is not built on this system.
pub fn size(system: &dyn System) -> u64 {
    gone(system).iter().map(|part| part.size).sum::<u64>()
        + english(system).map_or(0, |model| model.size)
}

/// Fetches a file, checks it and puts it in its place.
type Grab<'a> =
    dyn Fn(&str, &Path, u64, &str, &AtomicBool, &dyn Fn(u64)) -> Result<(), String> + 'a;

fn install(
    system: &dyn System,
    stop: &AtomicBool,
    tell: &dyn Fn(u64),
    grab: &Grab,
) -> Result<(), String> {
    const NO_PLACE: &str = "I cannot write the folder for the voice files.";
    let mut before = 0;
    for part in gone(system) {
        let into = folder(system, part.place).ok_or(NO_PLACE)?;
        fs::create_dir_all(&into).map_err(|_| NO_PLACE)?;
        let so_far = |got| tell(before + got);
        if let Some(inside) = part.inside {
            let fresh = into.join("unpacking");
            let _ = fs::remove_dir_all(&fresh);
            fs::create_dir_all(&fresh).map_err(|_| NO_PLACE)?;
            let done = unpack(system, part, inside, &fresh, &into, stop, &so_far, grab);
            let _ = fs::remove_dir_all(&fresh);
            done?;
        } else {
            let to = into.join(part.files[0]);
            grab(part.url, &to, part.size, part.sha256, stop, &so_far)?;
        }
        before += part.size;
    }
    if let Some(model) = english(system)
        && let models::Kind::Download { url, sha256, .. } = model.kind
        && let Some(to) = models::file(system, &model)
    {
        let so_far = |got| tell(before + got);
        grab(url, &to, model.size, sha256, stop, &so_far)?;
    }
    Ok(())
}

/// Only the files we name come out of the archive.
#[allow(clippy::too_many_arguments)]
fn unpack(
    system: &dyn System,
    part: &Part,
    inside: &str,
    fresh: &Path,
    into: &Path,
    stop: &AtomicBool,
    tell: &dyn Fn(u64),
    grab: &Grab,
) -> Result<(), String> {
    let archive = fresh.join("archive");
    grab(part.url, &archive, part.size, part.sha256, stop, tell)?;
    let names: Vec<String> = part
        .files
        .iter()
        .map(|file| format!("{inside}/{file}"))
        .collect();
    system.unpack(&archive, &names, fresh)?;
    if stop.load(Ordering::Relaxed) {
        return Err("Download stopped.".into());
    }
    for (name, file) in names.iter().zip(part.files) {
        fs::rename(fresh.join(name), into.join(file))
            .map_err(|_| "I could not put the voice files in their place. Is the disk full?")?;
    }
    Ok(())
}

/// Start fetching all that is missing, beside everything else.
pub fn download(system: Arc<dyn System>) -> Result<(), String> {
    let total = size(&*system);
    if total == 0 {
        return Err("The voice files are here already.".into());
    }
    if models::is_going(models::FIRST) {
        return Err("The English model is downloading. Wait for it, or stop it.".into());
    }
    models::begin(PACK, total, move |stop, tell| {
        install(&*system, stop, tell, &models::grab)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pretend::Pretend;
    use std::sync::Mutex;

    fn desk() -> (Pretend, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let desk = Pretend::new();
        desk.world().folder = Some(dir.path().to_owned());
        desk.world().knows_voices = true;
        (desk, dir)
    }

    fn pretend_grab(
        url: &str,
        to: &Path,
        size: u64,
        _: &str,
        _: &AtomicBool,
        tell: &dyn Fn(u64),
    ) -> Result<(), String> {
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, url).unwrap();
        tell(size);
        Ok(())
    }

    #[test]
    fn everything_missing_is_fetched_once_and_then_voice_is_whole() {
        let (desk, dir) = desk();
        let total = size(&desk);
        assert_eq!(
            total,
            PARTS.iter().map(|part| part.size).sum::<u64>() + english(&desk).unwrap().size
        );
        assert!(super::super::missing(&desk).is_some());
        let seen = Mutex::new(0);
        let tell = |got| *seen.lock().unwrap() = got;
        let stop = AtomicBool::new(false);
        install(&desk, &stop, &tell, &pretend_grab).unwrap();
        assert_eq!(*seen.lock().unwrap(), total);
        assert_eq!(size(&desk), 0);
        assert_eq!(super::super::missing(&desk), None);
        for folder in ["voice", "whisper"] {
            assert!(!dir.path().join(folder).join("unpacking").exists());
        }
        // One file gone: only its part comes again.
        fs::remove_file(dir.path().join("voice").join(TOKENS)).unwrap();
        assert_eq!(size(&desk), 349_886_476);
    }

    #[test]
    fn a_broken_download_leaves_nothing_half_done() {
        let (desk, dir) = desk();
        let stop = AtomicBool::new(false);
        let fail: &Grab = &|_, _, _, _, _, _| Err("broke off".into());
        assert!(install(&desk, &stop, &|_| {}, fail).is_err());
        assert!(!dir.path().join("whisper").join("unpacking").exists());
        // Stopped while unpacking: nothing is put in place.
        stop.store(true, Ordering::Relaxed);
        assert!(install(&desk, &stop, &|_| {}, &pretend_grab).is_err());
        assert!(
            !dir.path()
                .join("whisper")
                .join(crate::system::voice_pack::WHISPER)
                .exists()
        );
    }

    #[test]
    fn nothing_to_fetch_where_voice_is_not_built() {
        let (desk, _dir) = desk();
        desk.world().knows_voices = false;
        assert_eq!(gone(&desk).len(), 0);
    }

    #[test]
    fn where_the_ears_come_with_mikuda_only_the_model_is_fetched() {
        let (desk, dir) = desk();
        let ears = dir.path().join("ears");
        fs::write(&ears, "").unwrap();
        desk.world().ears = Some(ears);
        assert!(gone(&desk).is_empty());
        assert_eq!(size(&desk), english(&desk).unwrap().size);
        let stop = AtomicBool::new(false);
        install(&desk, &stop, &|_| {}, &pretend_grab).unwrap();
        assert_eq!(super::super::missing(&desk), None);
    }

    #[test]
    fn the_parts_are_checked_and_leave_the_gpl_folder_out() {
        for part in &PARTS {
            assert!(part.url.starts_with("https://github.com/"));
            assert_eq!(part.sha256.len(), 64);
            assert!(!part.files.iter().any(|file| file.contains("espeak")));
        }
    }

    /// The real archives, already downloaded into `MIKUDA_PACK_TEST`. Not part
    /// of the normal tests: it takes a minute and 700 MB in a new folder.
    #[test]
    #[ignore = "needs the real archives"]
    fn the_real_archives_unpack() {
        let from = PathBuf::from(std::env::var_os("MIKUDA_PACK_TEST").unwrap());
        let (desk, dir) = desk();
        desk.world().real_unpack = true;
        let grab =
            |url: &str, to: &Path, size, sha: &str, stop: &AtomicBool, tell: &dyn Fn(u64)| {
                let file = from.join(url.rsplit('/').next().unwrap());
                models::save(
                    &mut fs::File::open(file).unwrap(),
                    to,
                    size,
                    sha,
                    stop,
                    tell,
                )
            };
        install(&desk, &AtomicBool::new(false), &|_| {}, &grab).unwrap();
        assert_eq!(super::super::missing(&desk), None);
        assert!(!dir.path().join("voice").join("espeak-ng-data").exists());
    }
}
