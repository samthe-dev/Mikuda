//! `mikuda doctor`: for each part, fine or what is missing and how to fix it.
//! It sends nothing anywhere, never moves the mouse, and reads no key or
//! sign-in: it only looks whether they are there.

use std::{
    sync::{Arc, mpsc::channel},
    thread,
    time::Duration,
};

use serde_json::json;

use crate::{
    brain::{self, Choice, claude_code, codex, local_model},
    keys::{self, Found, Key},
    settings,
    system::System,
    voice,
};

/// Each check gets this long.
const LIMIT: Duration = Duration::from_secs(3);

pub struct Check {
    pub part: &'static str,
    pub fine: bool,
    pub words: String,
}

fn check(part: &'static str, found: Result<String, String>) -> Check {
    match found {
        Ok(words) => Check {
            part,
            fine: true,
            words,
        },
        Err(words) => Check {
            part,
            fine: false,
            words,
        },
    }
}

type Test = fn(&dyn System) -> Result<String, String>;

const TESTS: [(&str, Test); 14] = [
    ("Settings", |system| match settings::trouble(system) {
        Some(trouble) => Err(trouble.into()),
        None => Ok("Read fine, or not made yet.".into()),
    }),
    ("Monitors", |system| {
        let monitors = system.monitors()?;
        let scales: Vec<String> = monitors
            .iter()
            .map(|monitor| format!("{}%", monitor.dpi * 100 / 96))
            .collect();
        Ok(format!(
            "{} found, scaled {}.",
            monitors.len(),
            scales.join(", ")
        ))
    }),
    ("Picture", |system| {
        let monitors = system.monitors()?;
        let first = monitors.first().ok_or("There is no monitor.")?;
        let picture = system.capture(first)?;
        Ok(format!(
            "Seen, {} by {}. It stayed on this PC.",
            picture.width, picture.height
        ))
    }),
    ("Mouse and keyboard", |system| {
        let can = system.abilities();
        if can.control && can.see && can.watch_user {
            Ok("Allowed.".into())
        } else {
            Err(format!(
                "Not allowed yet: {} It is switched on once it was tested.",
                can.in_words()
            ))
        }
    }),
    ("Microphone", |system| {
        if system.sound_devices().0 {
            Ok("There is one. It was not opened.".into())
        } else {
            Err("No microphone found. Plug one in, or choose one in the sound settings.".into())
        }
    }),
    ("Speakers", |system| {
        if system.sound_devices().1 {
            Ok("There are some. Nothing was played.".into())
        } else {
            Err("No speakers found.".into())
        }
    }),
    ("Whisper and Kokoro", |system| {
        match voice::missing(system) {
            Some(why) => Err(why),
            None => Ok("Installed.".into()),
        }
    }),
    ("Voice ID", |system| Ok(voice::who::in_words(system))),
    ("llama.cpp", |system| {
        local_model::llama(system).map(|path| format!("Found at {}.", path.display()))
    }),
    ("Models", |system| {
        let Some(folder) = settings::get(system, "models_folder") else {
            return Err("No models folder chosen: mikuda brain local <folder>".into());
        };
        let found = brain::choices(system)
            .into_iter()
            .filter(|(choice, problem)| matches!(choice, Choice::Local(_)) && problem.is_none())
            .count();
        if found == 0 {
            Err(format!("No model found in {folder}."))
        } else {
            Ok(format!("{found} found in {folder}."))
        }
    }),
    ("Claude Code", |_| {
        let Some(path) = claude_code::find() else {
            return Err("Not installed. Only needed to use it as the brain.".into());
        };
        let signed_in = std::env::home_dir()
            .is_some_and(|home| home.join(".claude").join(".credentials.json").is_file());
        if signed_in {
            Ok(format!(
                "Found at {}, and it was signed in.",
                path.display()
            ))
        } else {
            Err(format!(
                "Found at {}, but maybe not signed in. Run claude once.",
                path.display()
            ))
        }
    }),
    ("Claude API key", |system| {
        key_there(system, Key::Claude, "the Claude API")
    }),
    ("Codex", |system| {
        let Some(path) = codex::find() else {
            return Err("Not installed. Only needed to use it as the brain.".into());
        };
        let home = codex::home(system)?;
        if codex::signed_in(&home) {
            Ok(format!(
                "Found at {}, and signed in for Mikuda.",
                path.display()
            ))
        } else {
            Err(codex::sign_in_words(system, &home))
        }
    }),
    ("Gemini API key", |system| {
        key_there(system, Key::Gemini, "Gemini Live")
    }),
];

/// Only whether a key is there, and where. It is never shown.
fn key_there(system: &dyn System, key: Key, for_what: &str) -> Result<String, String> {
    match keys::found(system, key) {
        Some(Found::Environment) => Ok(format!("{} is set. It is not shown.", key.environment())),
        Some(Found::Kept) => Ok("Kept in the system's safe store. It is not shown.".into()),
        None => Err(format!("Not there. Only needed for {for_what}.")),
    }
}

/// Every check, each beside the others and each in its own time.
pub fn checks(system: &Arc<dyn System>) -> Vec<Check> {
    let waiting: Vec<_> = TESTS
        .iter()
        .map(|(part, test)| {
            let (send, got) = channel();
            let (system, test) = (system.clone(), *test);
            thread::spawn(move || {
                let _ = send.send(test(&*system));
            });
            (*part, got)
        })
        .collect();
    waiting
        .into_iter()
        .map(|(part, got)| {
            let found = got
                .recv_timeout(LIMIT)
                .unwrap_or_else(|_| Err("It did not answer in 3 seconds.".into()));
            check(part, found)
        })
        .collect()
}

pub fn run(system: &Arc<dyn System>, as_json: bool) -> Result<(), String> {
    let all = checks(system);
    if as_json {
        let list: Vec<_> = all
            .iter()
            .map(|c| json!({ "part": c.part, "fine": c.fine, "words": c.words }))
            .collect();
        println!("{}", serde_json::Value::Array(list));
    } else {
        for c in &all {
            let mark = if c.fine { "fine " } else { "check" };
            println!("[{mark}] {}: {}", c.part, c.words);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pretend::Pretend;

    #[test]
    fn every_part_is_checked_and_nothing_is_touched() {
        let desk = Arc::new(Pretend::new());
        let system: Arc<dyn System> = desk.clone();
        let all = checks(&system);
        assert_eq!(all.len(), TESTS.len());
        let monitors = all.iter().find(|c| c.part == "Monitors").unwrap();
        assert!(monitors.fine, "{}", monitors.words);
        assert!(desk.world().sent.is_empty(), "nothing was sent");
        assert!(desk.world().opened.is_empty());
    }
}
