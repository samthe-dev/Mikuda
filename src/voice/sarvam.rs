//! Sarvam, in the cloud: hearing Bangla, and speaking it. Used only when the
//! user chose it and saved a Sarvam key, and never in private mode. The key
//! goes only to Sarvam. See `docs/describe/voice.md`, sections 4 and 6.

use std::time::Duration;

use base64::{Engine, prelude::BASE64_STANDARD};
use serde_json::{Value, json};

use super::models::Language;
use crate::{
    brain::messages::Secret,
    keys::{self, Key},
    settings,
    system::{SAY_RATE, System},
};

const HEAR: &str = "https://api.sarvam.ai/speech-to-text";
const SAY: &str = "https://api.sarvam.ai/text-to-speech";
const HEAR_MODEL: &str = "saaras:v4";
const SAY_MODEL: &str = "bulbul:v3";
const GIRL: &str = "priya";
const BOY: &str = "shubh";
const ONE_TIME: Duration = Duration::from_secs(20);
/// Sarvam takes at most this many letters at once.
const LONGEST: usize = 2_500;
const NO_KEY: &str = "Add your Sarvam key first, in Settings, Voice.";

fn agent() -> ureq::Agent {
    // The system's own TLS, named, or ureq looks for a provider this
    // program does not carry.
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(ONE_TIME))
        // Errors are read here, not thrown.
        .http_status_as_error(false)
        .build()
        .new_agent()
}

/// The key, if it may be used now.
fn key(system: &dyn System) -> Result<Secret, &'static str> {
    if settings::private(system) {
        return Err(settings::PRIVATE);
    }
    keys::get(system, Key::Sarvam).ok_or(NO_KEY)
}

/// A plain sentence for what Sarvam answered.
fn trouble(status: u16) -> &'static str {
    match status {
        401 | 403 => "Sarvam does not accept the key.",
        402 => "Your Sarvam credits are used up.",
        429 => "Sarvam is busy. Try again in a moment.",
        _ => "Sarvam did not answer. Try again.",
    }
}

/// The form for speech to text.
fn form(wav: &[u8], language: Language) -> (String, Vec<u8>) {
    const EDGE: &str = "mikuda-sarvam-41c8e0d7";
    let mut body = Vec::new();
    for (name, value) in [
        ("model", HEAR_MODEL),
        ("mode", "transcribe"),
        ("language_code", language.sarvam()),
    ] {
        let part = format!(
            "--{EDGE}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        body.extend(part.bytes());
    }
    let head = format!(
        "--{EDGE}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.wav\"\r\n\
         Content-Type: audio/wav\r\n\r\n"
    );
    body.extend(head.bytes());
    body.extend(wav);
    body.extend(format!("\r\n--{EDGE}--\r\n").bytes());
    (format!("multipart/form-data; boundary={EDGE}"), body)
}

/// Turn a sound file into words.
pub fn hear(system: &dyn System, wav: &[u8], language: Language) -> Result<String, &'static str> {
    let key = key(system)?;
    let (kind, body) = form(wav, language);
    let mut answer = agent()
        .post(HEAR)
        .header("api-subscription-key", key.reveal())
        .header("content-type", kind)
        .send(&body[..])
        .map_err(|_| "Sarvam cannot be reached. Is the internet on?")?;
    let status = answer.status().as_u16();
    if status != 200 {
        return Err(trouble(status));
    }
    let text = answer
        .body_mut()
        .read_to_string()
        .map_err(|_| "Sarvam's answer broke off.")?;
    let found: Value = serde_json::from_str(&text).map_err(|_| "Sarvam's answer was broken.")?;
    found["transcript"]
        .as_str()
        .map(str::to_owned)
        .ok_or("Sarvam's answer was broken.")
}

/// Whether Sarvam was simply not chosen: no key, or private mode.
pub fn not_asked(why: &str) -> bool {
    why == NO_KEY || why == settings::PRIVATE
}

/// Whether a sentence is Bangla: written in Bangla letters.
pub fn is_bangla(text: &str) -> bool {
    text.chars().any(|c| ('\u{0980}'..='\u{09FF}').contains(&c))
}

/// Say a sentence in Bangla, as sound at our own rate.
pub fn say(system: &dyn System, sentence: &str, boy: bool) -> Result<Vec<f32>, &'static str> {
    let key = key(system)?;
    let text: String = sentence.chars().take(LONGEST).collect();
    let asked = json!({
        "text": text,
        "language_code": Language::Bangla.sarvam(),
        "model": SAY_MODEL,
        "speaker": if boy { BOY } else { GIRL },
        "speech_sample_rate": SAY_RATE,
        "output_audio_codec": "wav",
    });
    let mut answer = agent()
        .post(SAY)
        .header("api-subscription-key", key.reveal())
        .header("content-type", "application/json")
        .send(asked.to_string().as_bytes())
        .map_err(|_| "Sarvam cannot be reached. Is the internet on?")?;
    let status = answer.status().as_u16();
    if status != 200 {
        return Err(trouble(status));
    }
    let text = answer
        .body_mut()
        .with_config()
        .limit(20_000_000)
        .read_to_string()
        .map_err(|_| "Sarvam's answer broke off.")?;
    sound_of(&text)
}

/// The sound in Sarvam's answer.
fn sound_of(answer: &str) -> Result<Vec<f32>, &'static str> {
    const BROKEN: &str = "Sarvam's sound was broken.";
    let found: Value = serde_json::from_str(answer).map_err(|_| BROKEN)?;
    let mut sound = Vec::new();
    for audio in found["audios"].as_array().ok_or(BROKEN)? {
        let bytes = BASE64_STANDARD
            .decode(audio.as_str().ok_or(BROKEN)?)
            .map_err(|_| BROKEN)?;
        let (rate, samples) = read_wav(&bytes).ok_or(BROKEN)?;
        sound.extend(at_our_rate(&samples, rate));
    }
    Ok(sound)
}

/// A plain 16-bit sound file: its rate and its samples, one channel.
fn read_wav(bytes: &[u8]) -> Option<(u32, Vec<f32>)> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let number = |at: usize, size: usize| -> Option<u32> {
        let part = bytes.get(at..at + size)?;
        Some(part.iter().rev().fold(0, |sum, b| sum << 8 | u32::from(*b)))
    };
    let (mut at, mut rate, mut channels, mut bits) = (12, 0, 0, 0);
    while at + 8 <= bytes.len() {
        let name = &bytes[at..at + 4];
        let size = number(at + 4, 4)? as usize;
        let body = at + 8;
        match name {
            b"fmt " => {
                channels = number(body + 2, 2)?;
                rate = number(body + 4, 4)?;
                bits = number(body + 14, 2)?;
            }
            b"data" => {
                if bits != 16 || channels == 0 || rate == 0 {
                    return None;
                }
                // Some makers write a size that is too big for a stream.
                let end = (body + size).min(bytes.len());
                let frames = bytes[body..end].as_chunks::<2>().0;
                let samples = frames
                    .chunks(channels as usize)
                    .map(|frame| f32::from(i16::from_le_bytes(frame[0])) / 32768.0)
                    .collect();
                return Some((rate, samples));
            }
            _ => {}
        }
        at = body + size + size % 2;
    }
    None
}

/// The same sound at our speakers' rate.
fn at_our_rate(sound: &[f32], rate: u32) -> Vec<f32> {
    if rate == SAY_RATE {
        return sound.to_vec();
    }
    let step = f64::from(rate) / f64::from(SAY_RATE);
    let count = (sound.len() as f64 / step) as usize;
    (0..count)
        .map(|n| {
            let at = n as f64 * step;
            let (index, part) = (at as usize, at.fract() as f32);
            let a = sound.get(index).copied().unwrap_or(0.0);
            let b = sound.get(index + 1).copied().unwrap_or(a);
            a + (b - a) * part
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pretend::Pretend;

    fn wav(rate: u32, samples: &[i16]) -> Vec<u8> {
        let size = samples.len() as u32 * 2;
        let mut file = Vec::new();
        file.extend(b"RIFF");
        file.extend((36 + size).to_le_bytes());
        file.extend(b"WAVEfmt ");
        file.extend(16_u32.to_le_bytes());
        file.extend(1_u16.to_le_bytes());
        file.extend(1_u16.to_le_bytes());
        file.extend(rate.to_le_bytes());
        file.extend((rate * 2).to_le_bytes());
        file.extend(2_u16.to_le_bytes());
        file.extend(16_u16.to_le_bytes());
        file.extend(b"data");
        file.extend(size.to_le_bytes());
        for sample in samples {
            file.extend(sample.to_le_bytes());
        }
        file
    }

    #[test]
    fn sarvams_sound_is_read_at_our_rate() {
        let ours = wav(SAY_RATE, &[0, 16384, -16384]);
        let answer = json!({"request_id": "x", "audios": [BASE64_STANDARD.encode(&ours)]});
        assert_eq!(sound_of(&answer.to_string()).unwrap(), [0.0, 0.5, -0.5]);
        let slower = wav(SAY_RATE / 2, &[0; 100]);
        let answer = json!({"audios": [BASE64_STANDARD.encode(&slower)]});
        assert_eq!(sound_of(&answer.to_string()).unwrap().len(), 200);
        for broken in [
            json!({}),
            json!({"audios": ["not base64!"]}),
            json!({"audios": ["AAAA"]}),
        ] {
            assert!(sound_of(&broken.to_string()).is_err(), "{broken}");
        }
    }

    #[test]
    fn the_form_names_the_model_and_the_language() {
        let (kind, body) = form(b"RIFF", Language::Bangla);
        let body = String::from_utf8_lossy(&body);
        assert!(kind.starts_with("multipart/form-data; boundary="));
        for part in [
            "saaras:v4",
            "transcribe",
            "bn-IN",
            "filename=\"a.wav\"",
            "RIFF",
        ] {
            assert!(body.contains(part), "{part}");
        }
    }

    #[test]
    fn bangla_is_known_by_its_letters() {
        assert!(is_bangla("ক্রোম খুলেছি।"));
        assert!(is_bangla("Chrome খুলেছি"));
        assert!(!is_bangla("Opened Chrome."));
    }

    #[test]
    fn nothing_is_sent_in_private_mode_or_without_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let desk = Pretend::new();
        desk.world().folder = Some(dir.path().to_owned());
        if keys::found(&desk, Key::Sarvam).is_some() {
            return;
        }
        assert!(
            say(&desk, "হ্যালো", false)
                .unwrap_err()
                .contains("Sarvam key")
        );
        keys::keep(&desk, Key::Sarvam, Some("sk_test_12345678")).unwrap();
        settings::set(&desk, &[("private", Some("true".into()))]).unwrap();
        assert_eq!(
            hear(&desk, b"RIFF", Language::Bangla),
            Err(settings::PRIVATE)
        );
        assert_eq!(say(&desk, "হ্যালো", true), Err(settings::PRIVATE));
    }
}
