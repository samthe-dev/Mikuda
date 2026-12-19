//! The voice process, `mikuda voice-process`: Kokoro through the sherpa-onnx
//! library. It runs apart from the app, so a fault in the library cannot take
//! Mikuda down.
//!
//! Each line in is `speaker speed<TAB>text`. Each reply is a byte count, then
//! that much 16-bit mono sound at 24 kHz. An empty reply first means ready.
//! The structs follow `c-api.h` of sherpa-onnx 2.0.4, which has no espeak-ng.
use std::{
    ffi::{CStr, CString, c_char, c_void},
    io::{BufRead, Write},
    path::Path,
    ptr::null,
};

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::HMODULE,
    System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW},
};

use crate::voice::{LIBRARY, LIST, MODEL, TOKENS, VOICES, words};

/// Made from the word list, with the endings it lacks.
const MORE: &str = "mikuda-words.txt";

#[repr(C)]
struct Vits {
    model: *const c_char,
    lexicon: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    noise_scale: f32,
    noise_scale_w: f32,
    length_scale: f32,
    dict_dir: *const c_char,
}

#[repr(C)]
struct Matcha {
    acoustic_model: *const c_char,
    vocoder: *const c_char,
    lexicon: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    noise_scale: f32,
    length_scale: f32,
    dict_dir: *const c_char,
}

#[repr(C)]
struct Kokoro {
    model: *const c_char,
    voices: *const c_char,
    tokens: *const c_char,
    data_dir: *const c_char,
    length_scale: f32,
    dict_dir: *const c_char,
    lexicon: *const c_char,
    lang: *const c_char,
}

#[repr(C)]
struct Kitten {
    paths: [*const c_char; 4],
    length_scale: f32,
    lexicon: *const c_char,
}

#[repr(C)]
struct Zipvoice {
    paths: [*const c_char; 6],
    scales: [f32; 4],
}

#[repr(C)]
struct Pocket {
    paths: [*const c_char; 7],
    cache: i32,
}

#[repr(C)]
struct Model {
    vits: Vits,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: [*const c_char; 7],
}

#[repr(C)]
struct Config {
    model: Model,
    rule_fsts: *const c_char,
    max_num_sentences: i32,
    rule_fars: *const c_char,
    silence_scale: f32,
}

#[repr(C)]
struct Audio {
    samples: *const f32,
    n: i32,
    sample_rate: i32,
}

type Create = unsafe extern "C" fn(*const Config) -> *const c_void;
type Generate = unsafe extern "C" fn(*const c_void, *const c_char, i32, f32) -> *const Audio;
type Free = unsafe extern "C" fn(*const Audio);

/// The sherpa-onnx library, which stays loaded until the process ends.
pub struct Library {
    #[cfg(windows)]
    handle: HMODULE,
    #[cfg(target_os = "linux")]
    handle: libloading::Library,
}

impl Library {
    #[cfg(windows)]
    pub fn load(folder: &Path) -> Result<Self, String> {
        let path: Vec<u16> = folder
            .join(LIBRARY)
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: the path ends in zero. The altered search path makes the
        // library find its own onnxruntime, not the one Windows ships.
        let library = unsafe {
            LoadLibraryExW(
                path.as_ptr(),
                std::ptr::null_mut(),
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
        };
        if library.is_null() {
            return Err(format!("Cannot load {LIBRARY}."));
        }
        Ok(Self { handle: library })
    }

    #[cfg(target_os = "linux")]
    pub fn load(folder: &Path) -> Result<Self, String> {
        // Its own onnxruntime sits beside it, and the library asks for it
        // by name; loading that one first, by its whole path, is what
        // makes the second load find it already here.
        let runtime = folder.join("libonnxruntime.so");
        if runtime.is_file() {
            // SAFETY: a library from the checked voice files, kept loaded.
            let _ = unsafe { libloading::Library::new(&runtime) }.map(std::mem::forget);
        }
        // SAFETY: a library from the checked voice files, kept loaded
        // until the process ends.
        let library = unsafe { libloading::Library::new(folder.join(LIBRARY)) }
            .map_err(|_| format!("Cannot load {LIBRARY}."))?;
        Ok(Self { handle: library })
    }

    pub fn find(&self, name: &CStr) -> Result<unsafe extern "system" fn() -> isize, String> {
        #[cfg(windows)]
        {
            // SAFETY: the library was loaded above and is never unloaded.
            unsafe { GetProcAddress(self.handle, name.as_ptr().cast()) }
                .ok_or_else(|| format!("{LIBRARY} is not version 2.0.4."))
        }
        #[cfg(target_os = "linux")]
        {
            // SAFETY: the library was loaded above and is never unloaded;
            // the name is only read.
            unsafe {
                self.handle
                    .get::<unsafe extern "system" fn() -> isize>(name.to_bytes())
            }
            .map(|found| *found)
            .map_err(|_| format!("{LIBRARY} is not version 2.0.4."))
        }
    }
}

struct Engine {
    tts: *const c_void,
    generate: Generate,
    free: Free,
}

impl Engine {
    fn load(folder: &Path, lists: &str) -> Result<Self, String> {
        let file = |name: &str| {
            CString::new(folder.join(name).to_string_lossy().as_bytes())
                .map_err(|_| "Bad voice folder name.".to_owned())
        };
        let (model, voices, tokens) = (file(MODEL)?, file(VOICES)?, file(TOKENS)?);
        let lists = CString::new(lists).map_err(|_| "Bad voice folder name.".to_owned())?;
        let library = Library::load(folder)?;
        let find = |name: &CStr| library.find(name);
        // SAFETY: each name is called with the signature in its C header.
        unsafe {
            let create: Create = std::mem::transmute(find(c"SherpaOnnxCreateOfflineTts")?);
            let generate: Generate = std::mem::transmute(find(c"SherpaOnnxOfflineTtsGenerate")?);
            let free: Free =
                std::mem::transmute(find(c"SherpaOnnxDestroyOfflineTtsGeneratedAudio")?);
            // All zeroes means "not used" for every field of the config.
            let mut config: Config = std::mem::zeroed();
            config.model.num_threads =
                std::thread::available_parallelism().map_or(4, |n| n.get().min(8)) as i32;
            config.model.kokoro.model = model.as_ptr();
            config.model.kokoro.voices = voices.as_ptr();
            config.model.kokoro.tokens = tokens.as_ptr();
            config.model.kokoro.lexicon = lists.as_ptr();
            config.model.kokoro.length_scale = 1.;
            config.max_num_sentences = 1;
            config.silence_scale = 0.2;
            config.rule_fsts = null();
            let tts = create(&config);
            if tts.is_null() {
                return Err("The voice model could not be loaded.".into());
            }
            Ok(Self {
                tts,
                generate,
                free,
            })
        }
    }

    fn say(&self, text: &str, speaker: i32, speed: f32) -> Vec<u8> {
        let Ok(text) = CString::new(text) else {
            return Vec::new();
        };
        // SAFETY: the engine is loaded, and the sound is copied before it is
        // freed.
        unsafe {
            let audio = (self.generate)(self.tts, text.as_ptr(), speaker, speed);
            if audio.is_null() {
                return Vec::new();
            }
            let samples = if (*audio).samples.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts((*audio).samples, (*audio).n.max(0) as usize)
            };
            let bytes = samples
                .iter()
                .flat_map(|s| ((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes())
                .collect();
            (self.free)(audio);
            bytes
        }
    }
}

fn reply(out: &mut impl Write, sound: &[u8]) -> std::io::Result<()> {
    out.write_all(&(sound.len() as u32).to_le_bytes())?;
    out.write_all(sound)?;
    out.flush()
}

pub fn serve(folder: &Path) -> Result<(), String> {
    let list = std::fs::read_to_string(folder.join(LIST))
        .map_err(|e| format!("Cannot read the word list ({})", e.kind()))?;
    let (more, known) = words::more_words(&list);
    let extra = folder.join(MORE);
    std::fs::write(&extra, more).map_err(|e| format!("Cannot write {MORE} ({})", e.kind()))?;
    let engine = Engine::load(
        folder,
        &format!("{},{}", folder.join(LIST).display(), extra.display()),
    )?;
    let mut out = std::io::stdout().lock();
    let gone = |e: std::io::Error| e.to_string();
    reply(&mut out, &[]).map_err(gone)?;
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(gone)?;
        let Some((head, text)) = line.split_once('\t') else {
            continue;
        };
        let mut head = head.split(' ');
        let speaker = head.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let speed = head.next().and_then(|n| n.parse().ok()).unwrap_or(1.);
        let text = words::speakable(text, &known);
        let sound = if text.is_empty() {
            Vec::new()
        } else {
            engine.say(&text, speaker, speed)
        };
        reply(&mut out, &sound).map_err(gone)?;
    }
    Ok(())
}
