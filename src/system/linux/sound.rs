//! The microphone and the speakers, through ALSA. On Mint, PipeWire
//! answers ALSA, so the usual device is the one the user chose there.
//! Devices speak their own rate and channels; this changes the sound to
//! and from the one channel Mikuda uses.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::SyncSender,
    },
    thread,
    time::Duration,
};

use cpal::{
    SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::system::{Caught, HEAR_RATE, PIECE, SAY_RATE, Speaker};

fn host() -> cpal::Host {
    cpal::default_host()
}

/// Whether there is a usual microphone and speakers. Neither is opened.
pub fn devices() -> (bool, bool) {
    let host = host();
    (
        host.default_input_device().is_some(),
        host.default_output_device().is_some(),
    )
}

/// Sound at one rate turned into sound at another, a piece at a time.
/// Plain straight lines between samples: enough for speech.
struct Resample {
    from: u32,
    to: u32,
    /// Where the next wanted sample sits in what is kept, in samples.
    at: f64,
    kept: Vec<f32>,
}

impl Resample {
    fn new(from: u32, to: u32) -> Self {
        Self {
            from,
            to,
            at: 0.0,
            kept: Vec::new(),
        }
    }

    fn feed(&mut self, sound: &[f32], out: &mut Vec<f32>) {
        if self.from == self.to {
            out.extend_from_slice(sound);
            return;
        }
        self.kept.extend_from_slice(sound);
        let step = f64::from(self.from) / f64::from(self.to);
        while (self.at as usize) + 1 < self.kept.len() {
            let whole = self.at as usize;
            let part = (self.at - whole as f64) as f32;
            out.push(self.kept[whole] * (1.0 - part) + self.kept[whole + 1] * part);
            self.at += step;
        }
        let done = (self.at as usize).min(self.kept.len());
        self.kept.drain(..done);
        self.at -= done as f64;
    }
}

/// Open while this lives.
struct Microphone(Arc<AtomicBool>);

impl Drop for Microphone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub fn microphone(out: SyncSender<Caught>) -> Box<dyn Send> {
    let closed = Arc::new(AtomicBool::new(false));
    let over = closed.clone();
    thread::Builder::new()
        .name("mikuda-microphone".into())
        .spawn(move || {
            if listen(&out, &over).is_err() && !over.load(Ordering::Relaxed) {
                let _ = out.try_send(Caught::Gone);
            }
        })
        .ok();
    Box::new(Microphone(closed))
}

fn listen(out: &SyncSender<Caught>, over: &AtomicBool) -> Result<(), String> {
    let device = host()
        .default_input_device()
        .ok_or("No microphone was found.")?;
    let config = device
        .default_input_config()
        .map_err(|_| "The microphone would not open.")?;
    let channels = usize::from(config.channels());
    let rate = config.sample_rate().0;
    let mut resample = Resample::new(rate, HEAR_RATE);
    let mut piece: Vec<f32> = Vec::with_capacity(PIECE);
    let out = out.clone();
    let gone = Arc::new(AtomicBool::new(false));
    let failed = gone.clone();
    let stream = match config.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            &config.config(),
            move |sound: &[f32], _| {
                let mono: Vec<f32> = sound
                    .chunks(channels.max(1))
                    .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
                    .collect();
                let mut ready = Vec::new();
                resample.feed(&mono, &mut ready);
                for sample in ready {
                    piece.push(sample);
                    if piece.len() == PIECE {
                        let _ = out.try_send(Caught::Sound(std::mem::take(&mut piece)));
                        piece = Vec::with_capacity(PIECE);
                    }
                }
            },
            move |_| failed.store(true, Ordering::Relaxed),
            None,
        ),
        _ => return Err("The microphone speaks a kind of sound Mikuda cannot read.".into()),
    }
    .map_err(|_| "The microphone would not open.")?;
    stream
        .play()
        .map_err(|_| "The microphone would not open.")?;
    while !over.load(Ordering::Relaxed) && !gone.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(50));
    }
    if gone.load(Ordering::Relaxed) && !over.load(Ordering::Relaxed) {
        return Err("The microphone went away.".into());
    }
    Ok(())
}

struct Queue {
    waiting: VecDeque<f32>,
    /// Samples the device has taken since the last cut.
    taken: usize,
}

pub struct Speakers {
    queue: Arc<Mutex<Queue>>,
    stream: Mutex<Option<Stream>>,
    rate: u32,
    channels: usize,
}

pub fn speaker() -> Option<Arc<dyn Speaker>> {
    let device = host().default_output_device()?;
    let config = device.default_output_config().ok()?;
    if config.sample_format() != SampleFormat::F32 {
        return None;
    }
    Some(Arc::new(Speakers {
        queue: Arc::new(Mutex::new(Queue {
            waiting: VecDeque::new(),
            taken: 0,
        })),
        stream: Mutex::new(None),
        rate: config.sample_rate().0,
        channels: usize::from(config.channels()),
    }))
}

impl Speakers {
    fn open(&self) {
        let mut held = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        if held.is_some() {
            return;
        }
        let Some(device) = host().default_output_device() else {
            return;
        };
        let config = StreamConfig {
            channels: self.channels as u16,
            sample_rate: cpal::SampleRate(self.rate),
            buffer_size: cpal::BufferSize::Default,
        };
        let queue = self.queue.clone();
        let channels = self.channels.max(1);
        let mut resample = Resample::new(SAY_RATE, self.rate);
        let mut ready: VecDeque<f32> = VecDeque::new();
        let stream = device.build_output_stream(
            &config,
            move |sound: &mut [f32], _| {
                if ready.is_empty() {
                    let mut queue = queue.lock().unwrap_or_else(|e| e.into_inner());
                    let take = queue.waiting.len().min(SAY_RATE as usize / 10);
                    let chunk: Vec<f32> = queue.waiting.drain(..take).collect();
                    queue.taken += take;
                    drop(queue);
                    let mut out = Vec::new();
                    resample.feed(&chunk, &mut out);
                    ready.extend(out);
                }
                for frame in sound.chunks_mut(channels) {
                    let sample = ready.pop_front().unwrap_or(0.0);
                    frame.fill(sample);
                }
            },
            |_| {},
            None,
        );
        if let Ok(stream) = stream {
            let _ = stream.play();
            *held = Some(stream);
        }
    }
}

impl Speaker for Speakers {
    fn play(&self, sound: &[f32]) {
        self.open();
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.waiting.extend(sound.iter().copied());
    }

    fn cut(&self) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.waiting.clear();
    }

    fn playing(&self) -> bool {
        let queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        !queue.waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_the_length_of_a_second() {
        let mut resample = Resample::new(48_000, HEAR_RATE);
        let mut out = Vec::new();
        for _ in 0..50 {
            resample.feed(&vec![0.5; 960], &mut out);
        }
        assert!((out.len() as i32 - HEAR_RATE as i32).abs() <= 2);
        assert!(out.iter().all(|sample| (*sample - 0.5).abs() < 0.01));
    }
}
