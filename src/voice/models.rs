//! Which model turns speech into text: Mikuda's suggestions, models the user
//! added, and Sarvam in the cloud. Nothing is downloaded until the user asks,
//! and a download is checked before it is used. See `docs/describe/voice.md`,
//! section 4.

use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use sha2::{Digest, Sha256};

use crate::{
    keys::{self, Key},
    settings,
    system::System,
};

/// The language that is spoken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Bangla,
    /// Found out from the sound.
    Any,
}

impl Language {
    pub fn read(word: &str) -> Option<Self> {
        match word {
            "en" => Some(Self::English),
            "bn" => Some(Self::Bangla),
            "auto" => Some(Self::Any),
            _ => None,
        }
    }

    /// As Whisper names it, and as it is written in our files.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Bangla => "bn",
            Self::Any => "auto",
        }
    }

    /// As Sarvam names it.
    pub fn sarvam(self) -> &'static str {
        match self {
            Self::English => "en-IN",
            Self::Bangla => "bn-IN",
            Self::Any => "unknown",
        }
    }

    pub fn in_words(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Bangla => "Bangla",
            Self::Any => "Many languages",
        }
    }
}

/// Where the model comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// One of ours, downloaded on request into the Whisper folder.
    Download {
        file: &'static str,
        url: &'static str,
        sha256: &'static str,
    },
    /// A Whisper file the user added.
    Own(PathBuf),
    /// Sarvam: the sound goes to the cloud.
    Cloud,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub id: String,
    pub title: String,
    pub about: String,
    /// In bytes, 0 if not known.
    pub size: u64,
    pub language: Language,
    pub kind: Kind,
}

/// What hears, once chosen.
#[derive(Clone, Debug, PartialEq)]
pub enum Ear {
    Whisper { model: PathBuf, language: Language },
    Sarvam { language: Language },
}

/// Used when nothing else is chosen: the English model Mikuda has always had.
pub const FIRST: &str = "english";
const OWN_FILE: &str = "hearing-models.txt";
const OWN: &str = "own-";
/// How every Whisper file begins.
const MAGIC: [u8; 4] = *b"lmgg";
/// Read this much at a time.
const PIECE: usize = 1 << 16;
const NAME_LONGEST: usize = 40;

fn ours() -> Vec<Model> {
    let model = |id: &str, title: &str, about: &str, size, language, kind| Model {
        id: id.into(),
        title: title.into(),
        about: about.into(),
        size,
        language,
        kind,
    };
    vec![
        model(
            FIRST,
            "English, fast",
            "Whisper base.en. Quick on any PC: about 0.3 s a sentence. English only.",
            147_964_211,
            Language::English,
            Kind::Download {
                file: "ggml-base.en.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin",
                sha256: "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002",
            },
        ),
        model(
            "bangla",
            "Bangla",
            "Whisper Medium, trained on Bangla. Far fewer mistakes than plain Whisper. \
             About 1 to 3 s a sentence. Apache 2.0.",
            823_414_983,
            Language::Bangla,
            Kind::Download {
                file: "bangla-whisper-medium-q8_0.bin",
                url: "https://huggingface.co/SayedShaun/bengali-whisper-medium-ggml/resolve/main/ggml-model-q8_0.bin",
                sha256: "a6827a244c5041a5c97a9d04e5b0a8076f0aad38faef5dbec8943d833dfe04eb",
            },
        ),
        model(
            "turbo",
            "Many languages",
            "Whisper Turbo, 99 languages, finds the language itself. Slower, and weaker in \
             Bangla than the Bangla model.",
            574_041_195,
            Language::Any,
            Kind::Download {
                file: "ggml-large-v3-turbo-q5_0.bin",
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
                sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
            },
        ),
        model(
            "sarvam",
            "Cloud: Sarvam",
            "The fewest mistakes in Bangla, and fast. No download. Your voice goes to Sarvam \
             in India. Needs a Sarvam key. Never in private mode.",
            0,
            Language::Bangla,
            Kind::Cloud,
        ),
    ]
}

fn whisper_folder(system: &dyn System) -> Option<PathBuf> {
    super::whisper_folder(system)
}

fn own_file(system: &dyn System) -> Option<PathBuf> {
    Some(system.data_folder()?.join(OWN_FILE))
}

/// The models the user added: one a line, `name<TAB>language<TAB>path`.
fn own(system: &dyn System) -> Vec<Model> {
    let Some(text) = own_file(system).and_then(|file| fs::read_to_string(file).ok()) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let (name, language, path) = (parts.next()?, parts.next()?, parts.next()?);
            let language = Language::read(language)?;
            Some(Model {
                id: format!("{OWN}{}", slug(name)),
                title: name.into(),
                about: format!("Added by you. {}.", language.in_words()),
                size: fs::metadata(path).map_or(0, |m| m.len()),
                language,
                kind: Kind::Own(PathBuf::from(path)),
            })
        })
        .collect()
}

fn slug(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

/// Every model there is to choose from, ours first.
pub fn all(system: &dyn System) -> Vec<Model> {
    let mut all = ours();
    all.extend(own(system));
    all
}

pub fn find(system: &dyn System, id: &str) -> Option<Model> {
    all(system).into_iter().find(|model| model.id == id)
}

/// Where the model's file is, if it has one.
pub fn file(system: &dyn System, model: &Model) -> Option<PathBuf> {
    match &model.kind {
        Kind::Download { file, .. } => Some(whisper_folder(system)?.join(file)),
        Kind::Own(path) => Some(path.clone()),
        Kind::Cloud => None,
    }
}

/// Whether it can be used now, or why not.
pub fn problem(system: &dyn System, model: &Model) -> Option<String> {
    match &model.kind {
        Kind::Cloud if settings::private(system) => Some(settings::PRIVATE.into()),
        Kind::Cloud if keys::found(system, Key::Sarvam).is_none() => {
            Some("Add your Sarvam key first.".into())
        }
        Kind::Cloud => None,
        Kind::Download { .. } => file(system, model)
            .filter(|file| file.is_file())
            .is_none()
            .then(|| "Not downloaded yet.".into()),
        Kind::Own(path) => {
            (!path.is_file()).then(|| format!("The file is not there any more: {}", path.display()))
        }
    }
}

pub fn chosen_id(system: &dyn System) -> String {
    settings::get(system, "hearing")
        .filter(|id| find(system, id).is_some())
        .unwrap_or_else(|| FIRST.into())
}

pub fn chosen(system: &dyn System) -> Model {
    find(system, &chosen_id(system))
        .or_else(|| find(system, FIRST))
        .expect("the first model is always there")
}

/// What hears now. An error says why it cannot.
pub fn ear(system: &dyn System) -> Result<Ear, String> {
    let model = chosen(system);
    if let Some(why) = problem(system, &model) {
        return Err(why);
    }
    Ok(match file(system, &model) {
        Some(model_file) => Ear::Whisper {
            model: model_file,
            language: model.language,
        },
        None => Ear::Sarvam {
            language: model.language,
        },
    })
}

/// Use this one from the next sentence on.
pub fn choose(system: &dyn System, id: &str) -> Result<Model, String> {
    let model = find(system, id).ok_or("I do not know that model.")?;
    if let Some(why) = problem(system, &model) {
        return Err(why);
    }
    settings::set(system, &[("hearing", Some(id.into()))])?;
    Ok(model)
}

/// Whether a file is a model that Mikuda's Whisper can read.
pub fn is_whisper(path: &Path) -> Result<(), String> {
    let mut start = [0; 4];
    let read = fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));
    match read {
        Err(_) if !path.is_file() => Err(format!("There is no file at {}.", path.display())),
        Err(_) => Err("I cannot read that file.".into()),
        Ok(()) if start == MAGIC => Ok(()),
        Ok(()) => Err(
            "That is not a Whisper model for whisper.cpp. Use a ggml .bin file: \
                       other formats, such as .safetensors, .onnx, .nemo or .gguf, do not work."
                .into(),
        ),
    }
}

/// Add a model the user downloaded. Returns its id.
pub fn add(system: &dyn System, name: &str, language: &str, path: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_LONGEST || name.chars().any(char::is_control)
    {
        return Err(format!("Give it a name of 1 to {NAME_LONGEST} letters."));
    }
    let language = Language::read(language).ok_or("Choose its language.")?;
    // "Copy as path" puts quotes around it.
    let path = path.trim().trim_matches('"').trim();
    if path.is_empty() || path.contains(['\t', '\n']) {
        return Err("Paste the path of the model file.".into());
    }
    is_whisper(Path::new(path))?;
    let id = format!("{OWN}{}", slug(name));
    if all(system).iter().any(|model| model.id == id) {
        return Err("A model with that name is there already.".into());
    }
    let file = own_file(system).ok_or("I could not remember that model.")?;
    let mut text = fs::read_to_string(&file).unwrap_or_default();
    text += &format!("{name}\t{}\t{path}\n", language.code());
    settings::write_safely(&file, &text).map_err(|_| "I could not remember that model.")?;
    Ok(id)
}

/// Forget a model the user added. Its file is not touched.
pub fn remove(system: &dyn System, id: &str) -> Result<(), String> {
    if !id.starts_with(OWN) {
        return Err("Only models you added can be removed.".into());
    }
    let file = own_file(system).ok_or("Nothing to remove.")?;
    let text = fs::read_to_string(&file).map_err(|_| "Nothing to remove.")?;
    let kept: String = text
        .lines()
        .filter(|line| {
            let name = line.split('\t').next().unwrap_or_default();
            format!("{OWN}{}", slug(name)) != id
        })
        .map(|line| format!("{line}\n"))
        .collect();
    settings::write_safely(&file, &kept).map_err(|_| "I could not change the list.")?;
    if settings::get(system, "hearing").as_deref() == Some(id) {
        settings::set(system, &[("hearing", None)])?;
    }
    Ok(())
}

/// How a download goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub got: u64,
    pub total: u64,
    /// Set when it failed.
    pub problem: Option<String>,
}

struct Going {
    progress: Progress,
    stop: Arc<AtomicBool>,
}

static GOING: Mutex<BTreeMap<String, Going>> = Mutex::new(BTreeMap::new());

fn going() -> std::sync::MutexGuard<'static, BTreeMap<String, Going>> {
    GOING.lock().unwrap_or_else(|e| e.into_inner())
}

/// How the download of a model goes, if one was started since Mikuda began.
pub fn progress(id: &str) -> Option<Progress> {
    going().get(id).map(|going| going.progress.clone())
}

/// Stop a download. What was fetched is thrown away.
pub fn stop(id: &str) {
    if let Some(going) = going().get(id) {
        going.stop.store(true, Ordering::Relaxed);
    }
}

/// Whether it is downloading now.
pub fn is_going(id: &str) -> bool {
    progress(id).is_some_and(|progress| progress.problem.is_none())
}

/// Start downloading one of ours, beside everything else.
pub fn download(system: Arc<dyn System>, id: &str) -> Result<(), String> {
    let model = find(&*system, id).ok_or("I do not know that model.")?;
    let Kind::Download { url, sha256, .. } = model.kind else {
        return Err("Only Mikuda's own models can be downloaded here.".into());
    };
    let to = file(&*system, &model).ok_or("There is no folder for models here.")?;
    if to.is_file() {
        return Err("It is downloaded already.".into());
    }
    // The voice files bring the English model too.
    if id == FIRST && is_going(super::pack::PACK) {
        return Err("It is coming with the voice files already.".into());
    }
    begin(id, model.size, move |stop, tell| {
        grab(url, &to, model.size, sha256, stop, tell)
    })
}

/// Run a download beside everything else, with its progress under this name.
pub(super) fn begin(
    id: &str,
    total: u64,
    work: impl FnOnce(&AtomicBool, &dyn Fn(u64)) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut going = going();
        if going
            .get(id)
            .is_some_and(|going| going.progress.problem.is_none())
        {
            return Err("It is downloading already.".into());
        }
        let progress = Progress {
            total,
            ..Progress::default()
        };
        let entry = Going {
            progress,
            stop: stop.clone(),
        };
        going.insert(id.into(), entry);
    }
    let id = id.to_owned();
    thread::spawn(move || {
        let tell = |got| {
            if let Some(going) = going().get_mut(&id) {
                going.progress.got = got;
            }
        };
        // A fault in the work must still be told, not leave the
        // download looking stuck for ever.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&stop, &tell)))
            .unwrap_or_else(|_| Err("The download broke. Try again.".into()));
        let mut going = going();
        match done {
            // Done: the file itself now says it is there.
            Ok(()) => drop(going.remove(&id)),
            Err(why) => {
                if let Some(entry) = going.get_mut(&id) {
                    entry.progress.problem = Some(why);
                }
            }
        }
    });
    Ok(())
}

/// Fetch a file, check it and put it in its place.
pub(super) fn grab(
    url: &str,
    to: &Path,
    size: u64,
    sha256: &str,
    stop: &AtomicBool,
    tell: &dyn Fn(u64),
) -> Result<(), String> {
    fetch(url, &mut |reader| {
        save(reader, to, size, sha256, stop, tell)
    })
}

/// Ask for the file and hand its bytes on.
fn fetch(
    url: &str,
    take: &mut dyn FnMut(&mut dyn Read) -> Result<(), String>,
) -> Result<(), String> {
    // The system's own TLS, as everywhere else: without naming it, ureq
    // looks for a provider this program does not carry, and the download
    // thread dies before the first byte.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(20)))
        .build()
        .new_agent();
    let answer = agent
        .get(url)
        .call()
        .map_err(|_| "The download could not start. Is the internet on?")?;
    let mut reader = answer.into_body().into_reader();
    take(&mut reader)
}

/// Write it beside its place, check it, and only then put it in its place.
pub(super) fn save(
    from: &mut dyn Read,
    to: &Path,
    size: u64,
    sha256: &str,
    stop: &AtomicBool,
    tell: &dyn Fn(u64),
) -> Result<(), String> {
    const BROKEN: &str = "The download was broken. Try again.";
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder).map_err(|_| "I cannot write the model's folder.")?;
    }
    let part = to.with_extension("part");
    let result = (|| {
        let mut out = fs::File::create(&part).map_err(|_| "I cannot write the model's file.")?;
        let mut hash = Sha256::new();
        let mut piece = vec![0; PIECE];
        let mut got = 0_u64;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err("Download stopped.".to_owned());
            }
            let count = from
                .read(&mut piece)
                .map_err(|_| "The download broke off. Try again.")?;
            if count == 0 {
                break;
            }
            got += count as u64;
            if size > 0 && got > size {
                return Err(BROKEN.into());
            }
            hash.update(&piece[..count]);
            out.write_all(&piece[..count])
                .map_err(|_| "The disk is full, or I cannot write there.")?;
            tell(got);
        }
        out.flush().map_err(|_| BROKEN)?;
        let found: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if (size > 0 && got != size) || found != sha256 {
            return Err(BROKEN.into());
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            fs::rename(&part, to).map_err(|_| "I could not put the model in its place.".into())
        }
        Err(why) => {
            let _ = fs::remove_file(&part);
            Err(why)
        }
    }
}

/// How big, in words.
pub fn size_in_words(bytes: u64) -> String {
    const MB: u64 = 1_000_000;
    match bytes {
        0 => String::new(),
        bytes if bytes >= 1_000 * MB => format!("{:.1} GB", bytes as f64 / (1_000 * MB) as f64),
        bytes => format!("{} MB", (bytes + MB / 2) / MB),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pretend::Pretend;

    fn desk() -> (Pretend, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let desk = Pretend::new();
        desk.world().folder = Some(dir.path().to_owned());
        // The big folder, where Whisper lives, needs this.
        desk.world().knows_voices = true;
        (desk, dir)
    }

    fn whisper_file(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, b"lmgg and the rest").unwrap();
        path
    }

    #[test]
    fn english_is_used_until_another_is_chosen() {
        let (desk, _dir) = desk();
        assert_eq!(chosen_id(&desk), FIRST);
        assert_eq!(chosen(&desk).language, Language::English);
        // Not downloaded: it cannot be chosen, and English stays.
        assert!(choose(&desk, "bangla").is_err());
        assert_eq!(chosen_id(&desk), FIRST);
        assert!(choose(&desk, "klingon").is_err());
    }

    #[test]
    fn a_downloaded_model_can_be_chosen_and_hears_its_language() {
        let (desk, _dir) = desk();
        let bangla = find(&desk, "bangla").unwrap();
        let path = file(&desk, &bangla).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        whisper_file(path.parent().unwrap(), "bangla-whisper-medium-q8_0.bin");
        assert_eq!(problem(&desk, &bangla), None);
        choose(&desk, "bangla").unwrap();
        assert_eq!(
            ear(&desk),
            Ok(Ear::Whisper {
                model: path.clone(),
                language: Language::Bangla
            })
        );
        // Gone again: it says so, and is not used.
        fs::remove_file(&path).unwrap();
        assert!(ear(&desk).is_err());
    }

    #[test]
    fn the_cloud_needs_a_key_and_never_works_in_private_mode() {
        let (desk, _dir) = desk();
        if keys::found(&desk, Key::Sarvam).is_some() {
            return;
        }
        let sarvam = find(&desk, "sarvam").unwrap();
        assert!(problem(&desk, &sarvam).unwrap().contains("Sarvam key"));
        keys::keep(&desk, Key::Sarvam, Some("sk_test_12345678")).unwrap();
        assert_eq!(problem(&desk, &sarvam), None);
        choose(&desk, "sarvam").unwrap();
        assert_eq!(
            ear(&desk),
            Ok(Ear::Sarvam {
                language: Language::Bangla
            })
        );
        settings::set(&desk, &[("private", Some("true".into()))]).unwrap();
        assert_eq!(ear(&desk), Err(settings::PRIVATE.into()));
    }

    #[test]
    fn only_whisper_files_can_be_added() {
        let (desk, dir) = desk();
        let good = whisper_file(dir.path(), "my model.bin");
        let bad = dir.path().join("model.safetensors");
        fs::write(&bad, b"{\"not\": 1}").unwrap();
        assert!(add(&desk, "Mine", "bn", &bad.display().to_string()).is_err());
        assert!(add(&desk, "Mine", "xx", &good.display().to_string()).is_err());
        assert!(add(&desk, "", "bn", &good.display().to_string()).is_err());
        assert!(add(&desk, "Mine", "bn", "C:\\not\\there.bin").is_err());
        // "Copy as path" adds quotes.
        let id = add(&desk, "My Bangla", "bn", &format!("\"{}\"", good.display())).unwrap();
        assert_eq!(id, "own-my-bangla");
        assert!(add(&desk, "My Bangla", "bn", &good.display().to_string()).is_err());
        let mine = find(&desk, &id).unwrap();
        assert_eq!(mine.kind, Kind::Own(good.clone()));
        assert_eq!(mine.language, Language::Bangla);
        choose(&desk, &id).unwrap();
        assert!(matches!(
            ear(&desk),
            Ok(Ear::Whisper {
                language: Language::Bangla,
                ..
            })
        ));
        // Removing forgets it, keeps the file, and English comes back.
        assert!(remove(&desk, "bangla").is_err());
        remove(&desk, &id).unwrap();
        assert!(good.is_file());
        assert_eq!(find(&desk, &id), None);
        assert_eq!(chosen_id(&desk), FIRST);
    }

    #[test]
    fn a_download_is_used_only_when_it_is_whole_and_right() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("m.bin");
        let bytes = b"lmgg model";
        let right = "3413e69ff2db8852911b82a07a9a49e44d056d5fd4ba84272ce27f2822c3a921";
        let stop = AtomicBool::new(false);
        let seen = Mutex::new(0);
        let tell = |got| *seen.lock().unwrap() = got;
        // A wrong check, a wrong size, and a stop leave nothing behind.
        let wrong = "0".repeat(64);
        assert!(save(&mut &bytes[..], &to, 10, &wrong, &stop, &tell).is_err());
        assert!(save(&mut &bytes[..], &to, 9, right, &stop, &tell).is_err());
        assert!(save(&mut &bytes[..], &to, 11, right, &stop, &tell).is_err());
        stop.store(true, Ordering::Relaxed);
        assert_eq!(
            save(&mut &bytes[..], &to, 10, right, &stop, &tell),
            Err("Download stopped.".into())
        );
        assert!(!to.exists() && !to.with_extension("part").exists());
        stop.store(false, Ordering::Relaxed);
        save(&mut &bytes[..], &to, 10, right, &stop, &tell).unwrap();
        assert_eq!(fs::read(&to).unwrap(), bytes);
        assert_eq!(*seen.lock().unwrap(), 10);
    }

    #[test]
    fn our_models_are_whisper_files_with_a_check() {
        for model in ours() {
            if let Kind::Download { url, sha256, file } = model.kind {
                assert!(url.starts_with("https://huggingface.co/"), "{url}");
                assert_eq!(sha256.len(), 64);
                assert!(file.ends_with(".bin"));
                assert!(model.size > 100_000_000);
            }
        }
        assert_eq!(size_in_words(823_414_983), "823 MB");
        assert_eq!(size_in_words(1_600_000_000), "1.6 GB");
    }
}
