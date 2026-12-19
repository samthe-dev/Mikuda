//! The Voice ID process, `mikuda who-process`: sound in, and out a row of
//! numbers that stands for the voice. Both stay in memory.
//!
//! The struct and calls follow `c-api.h` of sherpa-onnx 2.0.4.
use std::{
    ffi::{CString, c_char, c_void},
    mem::transmute,
    path::Path,
};

use super::voice_process::Library;
use crate::{
    system::HEAR_RATE,
    voice::who::{WHO_MODEL, give, take},
};

/// More than this is not a sentence.
const LONGEST: usize = HEAR_RATE as usize * 60;
const THREADS: i32 = 4;

#[repr(C)]
struct Config {
    model: *const c_char,
    num_threads: i32,
    debug: i32,
    provider: *const c_char,
}

type Create = unsafe extern "C" fn(*const Config) -> *const c_void;
type Size = unsafe extern "C" fn(*const c_void) -> i32;
type NewStream = unsafe extern "C" fn(*const c_void) -> *const c_void;
type Accept = unsafe extern "C" fn(*const c_void, i32, *const f32, i32);
type OnStream = unsafe extern "C" fn(*const c_void);
type Ready = unsafe extern "C" fn(*const c_void, *const c_void) -> i32;
type Compute = unsafe extern "C" fn(*const c_void, *const c_void) -> *const f32;
type Free = unsafe extern "C" fn(*const f32);

struct Engine {
    model: *const c_void,
    size: usize,
    new_stream: NewStream,
    accept: Accept,
    finish: OnStream,
    end_stream: OnStream,
    ready: Ready,
    compute: Compute,
    free: Free,
}

impl Engine {
    fn load(folder: &Path) -> Result<Self, String> {
        let file = CString::new(folder.join(WHO_MODEL).to_string_lossy().as_bytes())
            .map_err(|_| "Bad voice folder name.")?;
        let library = Library::load(folder)?;
        // SAFETY: each name is called with the signature in its C header, and
        // the config and its strings live through the call.
        unsafe {
            let create: Create =
                transmute(library.find(c"SherpaOnnxCreateSpeakerEmbeddingExtractor")?);
            let size: Size = transmute(library.find(c"SherpaOnnxSpeakerEmbeddingExtractorDim")?);
            let new_stream: NewStream =
                transmute(library.find(c"SherpaOnnxSpeakerEmbeddingExtractorCreateStream")?);
            let accept: Accept = transmute(library.find(c"SherpaOnnxOnlineStreamAcceptWaveform")?);
            let finish: OnStream = transmute(library.find(c"SherpaOnnxOnlineStreamInputFinished")?);
            let end_stream: OnStream = transmute(library.find(c"SherpaOnnxDestroyOnlineStream")?);
            let ready: Ready =
                transmute(library.find(c"SherpaOnnxSpeakerEmbeddingExtractorIsReady")?);
            let compute: Compute =
                transmute(library.find(c"SherpaOnnxSpeakerEmbeddingExtractorComputeEmbedding")?);
            let free: Free =
                transmute(library.find(c"SherpaOnnxSpeakerEmbeddingExtractorDestroyEmbedding")?);
            let model = create(&Config {
                model: file.as_ptr(),
                num_threads: THREADS,
                debug: 0,
                provider: c"cpu".as_ptr(),
            });
            if model.is_null() {
                return Err("The Voice ID model could not be loaded.".into());
            }
            Ok(Self {
                model,
                size: size(model).max(0) as usize,
                new_stream,
                accept,
                finish,
                end_stream,
                ready,
                compute,
                free,
            })
        }
    }

    /// Empty when the sound is too short for the model.
    fn print(&self, sound: &[f32]) -> Vec<f32> {
        if sound.is_empty() {
            return Vec::new();
        }
        // SAFETY: the engine is loaded, the sound is at most a minute long,
        // and the numbers are copied before they are freed.
        unsafe {
            let stream = (self.new_stream)(self.model);
            if stream.is_null() {
                return Vec::new();
            }
            (self.accept)(stream, HEAR_RATE as i32, sound.as_ptr(), sound.len() as i32);
            (self.finish)(stream);
            let mut print = Vec::new();
            if (self.ready)(self.model, stream) != 0 {
                let numbers = (self.compute)(self.model, stream);
                if !numbers.is_null() {
                    print = std::slice::from_raw_parts(numbers, self.size).to_vec();
                    (self.free)(numbers);
                }
            }
            (self.end_stream)(stream);
            print
        }
    }
}

pub fn serve(folder: &Path) -> Result<(), String> {
    let engine = Engine::load(folder)?;
    let mut out = std::io::stdout().lock();
    let mut sounds = std::io::stdin().lock();
    let gone = |e: std::io::Error| e.to_string();
    give(&mut out, &[]).map_err(gone)?;
    // Ends when Mikuda closes the pipe.
    while let Ok(sound) = take(&mut sounds, LONGEST) {
        give(&mut out, &engine.print(&sound)).map_err(gone)?;
    }
    Ok(())
}
