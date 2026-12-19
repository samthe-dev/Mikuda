//! Hearing and speaking. Everything runs on this PC. See
//! `docs/describe/voice.md`.
//!
//! It runs beside the window and the work. It may ask for work and stop it, but
//! it has no way to say yes to a question: only a real click can.

pub mod heard;
pub mod models;
pub mod mouth;
pub mod pack;
mod sarvam;
pub mod settings;
mod sounds;
mod split;
mod whisper;
pub mod who;
#[allow(dead_code)] // Mac and Linux have no voice process yet.
pub mod words;

#[cfg(test)]
mod tests;

use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel, sync_channel},
    },
    thread,
    time::Duration,
};

use crate::{
    guard::{Guard, State},
    system::{Caught, HEAR_RATE, System},
    ui::{Panel, wording},
};
use heard::{Cut, Ears, FOLLOW, How, cut_in, follow_up, hint};
use mouth::{Kokoro, Mouth, Voices};
use settings::{Settings, TalkKey};
use split::{Splitter, Step, has_speech, loudness, spoken};
use whisper::{Job, Text};
use who::{Apart, Check, Print, Verdict, VoiceId};

/// The one that is downloaded, from the archive for this system.
const WHISPER: &str = crate::system::voice_pack::WHISPER;

/// The files of the voice.
pub const LIBRARY: &str = crate::system::voice_pack::LIBRARY;
pub const MODEL: &str = "model.onnx";
pub const VOICES: &str = "voices.bin";
pub const TOKENS: &str = "tokens.txt";
pub const LIST: &str = "lexicon-us-en.txt";

/// The end of the last word, after the key is let go.
const TAIL: Duration = Duration::from_millis(200);
/// Whisper hears 30 seconds at once.
const LONGEST_HELD: usize = HEAR_RATE as usize * 28;
/// How much is looked through for "stop" while Mikuda talks, and how often.
const RECENT: usize = HEAR_RATE as usize * 22 / 10;
const LOOK: Duration = Duration::from_secs(1);
/// This much sound after Mikuda's own voice is enough to know a voice by: a
/// second, and the quiet at the end.
const ALONE: usize = HEAR_RATE as usize * 3 / 2;
/// A voice is checked in far less. After this the check is broken.
const CHECKED: Duration = Duration::from_secs(5);
/// Learning ends by itself when nobody reads for this long.
const READING: Duration = Duration::from_secs(60);
/// Verdicts kept, for words that are still on their way.
const VERDICTS: usize = 20;
const NOT_CHANGED: &str = "Learning stopped. Nothing was changed.";
/// Before trying a microphone again that went away.
const AGAIN: Duration = Duration::from_secs(3);
/// The brain gets a request at the latest after this long.
const HANDED_OVER: Duration = Duration::from_secs(2);
/// Pieces that wait at most. More are lost, and the device never waits.
const PIECES: usize = 100;

fn whisper_folder(system: &dyn System) -> Option<PathBuf> {
    Some(system.big_folder()?.join("whisper"))
}

/// The program that hears.
fn ears_file(system: &dyn System) -> Option<PathBuf> {
    system
        .ears()
        .or_else(|| Some(whisper_folder(system)?.join(WHISPER)))
}

fn voice_folder(system: &dyn System) -> Option<PathBuf> {
    Some(system.big_folder()?.join("voice"))
}

/// What is not there yet, in plain words.
pub fn missing(system: &dyn System) -> Option<String> {
    let Some((ears, voice)) = ears_file(system).zip(voice_folder(system)) else {
        return Some("Voice is not built on this system yet.".into());
    };
    let mut files = vec![ears];
    if system.speaks() {
        files.extend([LIBRARY, MODEL, VOICES, TOKENS, LIST].map(|file| voice.join(file)));
    }
    // The chosen speech model too, unless it is in the cloud.
    let model = models::file(system, &models::chosen(system));
    let gone = files
        .into_iter()
        .chain(model)
        .find(|file| !file.is_file())?;
    Some(format!(
        "Voice is not installed: {} is missing.",
        gone.display()
    ))
}

struct Microphone {
    /// Closes it when dropped.
    _open: Box<dyn Send>,
    sound: Receiver<Caught>,
}

/// A recording while the talk key is down.
struct Held {
    sound: Vec<f32>,
    /// Set once the key was let go.
    until: Option<Duration>,
}

/// Something being said without the key.
struct Speaking {
    how: How,
    /// Already being turned into text, in case it is over.
    early: Option<(u64, Option<Result<String, &'static str>>)>,
    /// How much sound came since Mikuda itself was last heard.
    alone: usize,
}

/// A request whose voice is still being checked.
struct Unchecked {
    id: u64,
    text: String,
    how: How,
    since: Duration,
}

/// What the app window can change while Mikuda runs.
pub struct Controls {
    pub wake: AtomicBool,
    pub speak: AtomicBool,
    /// Down and up, as the talk key does.
    talk: Mutex<Option<Sender<bool>>>,
    /// Whether answers can be spoken here at all.
    pub can_speak: bool,
    /// Whose voice is answered to.
    pub id: VoiceId,
}

impl Controls {
    /// Switches with no microphone behind them.
    #[cfg(test)]
    pub fn for_tests(system: Arc<dyn System>, wake: bool, speak: bool) -> Self {
        Self {
            wake: AtomicBool::new(wake),
            speak: AtomicBool::new(speak),
            talk: Mutex::new(None),
            can_speak: true,
            id: VoiceId::load(system),
        }
    }

    /// The microphone button of the app window: like holding the talk key.
    pub fn talk(&self, down: bool) {
        if let Some(talk) = &*self.talk.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = talk.send(down);
        }
    }
}

/// Ids of sound that does not need to become text any more.
type Unwanted = Arc<Mutex<Vec<u64>>>;

struct Voice {
    system: Arc<dyn System>,
    guard: Arc<Guard>,
    panel: Panel,
    mouth: Option<Arc<Mouth>>,
    wake: bool,
    switches: Arc<Controls>,
    keys: Receiver<bool>,
    ask: Sender<String>,
    jobs: Sender<Job>,
    texts: Receiver<Text>,
    unwanted: Unwanted,
    checks: Sender<Check>,
    prints: Receiver<Print>,

    /// The Voice ID model is wanted.
    checking: bool,
    verdicts: VecDeque<(u64, Verdict)>,
    unchecked: Vec<Unchecked>,
    /// Set while the user reads sentences aloud: when the last one came.
    learning: Option<Duration>,
    /// The sentence that is being looked at.
    reading: Option<u64>,

    microphone: Option<Microphone>,
    /// How often in a row it failed, and when to try again.
    gone: u32,
    again: Duration,

    held: Option<Held>,
    ears: Ears,
    splitter: Splitter,
    speaking: Option<Speaking>,
    /// Said, and waiting to become text.
    waiting: Vec<(u64, How)>,
    count: u64,
    /// Until when a follow-up needs no name.
    follow: Option<Duration>,
    recent: VecDeque<f32>,
    look: Option<u64>,
    looked: Duration,
    /// When a request was handed over that did not begin yet.
    asked: Option<Duration>,
    /// The guard shows that Mikuda listens because of us.
    listening: bool,
    level: f32,
}

impl Voice {
    fn tick(&mut self) {
        let now = self.system.now();
        self.switch();
        let audible = self.mouth.as_ref().is_some_and(|mouth| mouth.audible());
        self.watch_state();
        while let Ok(down) = self.keys.try_recv() {
            self.key(down, now);
        }
        self.look_after_microphone(now);
        self.take_sound(now, audible);
        if self
            .held
            .as_ref()
            .is_some_and(|held| held.until.is_some_and(|until| now >= until))
        {
            self.let_go(now);
        }
        self.take_prints(now);
        while let Ok((id, text)) = self.texts.try_recv() {
            self.text(id, text, now);
        }
        self.look_at_unchecked(now);
        self.look_for_stop(now, audible);
        self.show(now, audible);
        if let Some(mouth) = &self.mouth
            && mouth.trouble()
        {
            self.panel.tell(wording::NO_VOICE);
        }
    }

    /// Follow the switches of the app window.
    fn switch(&mut self) {
        let wake = self.switches.wake.load(Ordering::Relaxed);
        if wake != self.wake {
            self.wake = wake;
            if wake {
                let _ = self.jobs.send(Job::Warm);
            } else {
                // The microphone closes at once.
                self.forget();
            }
        }
        if let Some(mouth) = &self.mouth {
            mouth.mute(!self.switches.speak.load(Ordering::Relaxed));
        }
        let learning = self.switches.id.learning();
        let checking = learning || self.switches.id.on();
        if checking != self.checking {
            self.checking = checking;
            let check = if checking { Check::Warm } else { Check::Rest };
            let _ = self.checks.send(check);
        }
        self.learn(learning);
    }

    /// Learning the user's voice begins and ends here. Nothing that is read
    /// aloud becomes text or a request.
    fn learn(&mut self, wanted: bool) {
        let now = self.system.now();
        match self.learning {
            None if wanted => {
                self.forget();
                self.quiet();
                self.learning = Some(now);
                self.again = now;
            }
            Some(_) if !wanted => {
                self.learning = None;
                self.reading = None;
                self.splitter.forget();
            }
            Some(last) => {
                if self.busy() || self.guard.state() == State::Typing || self.held.is_some() {
                    self.switches.id.cancel(NOT_CHANGED);
                } else if now.saturating_sub(last) >= READING {
                    let why = "I heard nothing for a minute, so I stopped listening.";
                    self.switches.id.cancel(why);
                }
            }
            None => {}
        }
    }

    fn take_prints(&mut self, now: Duration) {
        while let Ok((id, print)) = self.prints.try_recv() {
            if self.reading == Some(id) {
                self.reading = None;
                self.learning = Some(now);
                self.switches.id.heard(print);
            } else {
                self.judged(id, self.switches.id.whose(print));
            }
        }
    }

    fn judged(&mut self, id: u64, verdict: Verdict) {
        self.verdicts.push_back((id, verdict));
        if self.verdicts.len() > VERDICTS {
            self.verdicts.pop_front();
        }
    }

    fn verdict(&self, id: u64) -> Option<Verdict> {
        let found = self.verdicts.iter().find(|(other, _)| *other == id);
        found.map(|(_, verdict)| *verdict)
    }

    /// Go on with the requests whose voice is known by now.
    fn look_at_unchecked(&mut self, now: Duration) {
        for one in std::mem::take(&mut self.unchecked) {
            if self.verdict(one.id).is_none() {
                if now.saturating_sub(one.since) < CHECKED {
                    self.unchecked.push(one);
                    continue;
                }
                self.judged(one.id, Verdict::Broken);
            }
            self.heard(Ok(one.text), one.how, one.id, now);
        }
    }

    /// A request in another voice, or in one that could not be checked. It
    /// changes nothing, and what was said is kept nowhere.
    fn refuse(&self, verdict: Verdict, addressed: bool) {
        let words = match verdict {
            Verdict::Broken => wording::CANNOT_CHECK,
            Verdict::Unsure => wording::NOT_SURE,
            // Talk in the room was not meant for Mikuda.
            _ if !addressed => return,
            _ => wording::ONLY_MINE,
        };
        if self.busy() {
            use crate::guard::Display;
            self.panel.step(words);
        } else {
            self.panel.tell(words);
        }
    }

    fn busy(&self) -> bool {
        matches!(self.guard.state(), State::Running | State::Asking)
    }

    /// Whether "stop" has something to stop: the work, or a job beside it.
    fn stoppable(&self) -> bool {
        self.busy() || self.guard.beside()
    }

    /// The user stopped, took over or types: nothing half heard may go on.
    fn watch_state(&mut self) {
        let state = self.guard.state();
        if matches!(state, State::Running | State::Asking) {
            self.asked = None;
        }
        if self.listening && state != State::Listening {
            self.listening = false;
            self.switches.id.cancel(NOT_CHANGED);
            if matches!(state, State::Stopped | State::Paused | State::Typing) {
                self.forget();
                self.held = None;
            }
        }
        if matches!(state, State::Stopped | State::Paused) {
            self.ears.armed_until = None;
            // The last words may arrive a moment after the stop.
            // A timer that rings now is said all the same.
            if let Some(mouth) = &self.mouth
                && mouth.busy()
                && !self.panel.ringing()
            {
                mouth.cut();
            }
        }
    }

    fn forget(&mut self) {
        self.splitter.forget();
        self.cancel_early();
        self.speaking = None;
        self.waiting.clear();
        self.unchecked.clear();
        self.ears.armed_until = None;
        self.follow = None;
    }

    fn key(&mut self, down: bool, now: Duration) {
        if !down {
            if let Some(held) = &mut self.held {
                held.until = Some(now + TAIL);
            }
            return;
        }
        if let Some(mouth) = &self.mouth {
            mouth.cut();
            mouth.warm();
        }
        let _ = self.jobs.send(Job::Warm);
        self.splitter.forget();
        self.cancel_early();
        self.speaking = None;
        self.held = Some(Held {
            sound: Vec::new(),
            until: None,
        });
        // The key is worth another try at once.
        self.again = now;
    }

    /// Open only while the name is listened for or the key is held.
    fn look_after_microphone(&mut self, now: Duration) {
        let wanted = self.wake || self.held.is_some() || self.learning.is_some();
        if !wanted {
            self.microphone = None;
            self.gone = 0;
        } else if self.microphone.is_none() && now >= self.again {
            let (out, sound) = sync_channel(PIECES);
            match self.system.microphone(out) {
                Some(open) => self.microphone = Some(Microphone { _open: open, sound }),
                None => self.lost(now),
            }
        }
    }

    fn lost(&mut self, now: Duration) {
        self.microphone = None;
        self.gone += 1;
        // Once is a short gap, as when another device is plugged in.
        if self.gone == 1 {
            return;
        }
        self.again = now + AGAIN;
        self.forget();
        self.switches.id.cancel(wording::NO_MICROPHONE);
        if self.held.take().is_some() || self.gone == 2 {
            self.panel.tell(wording::NO_MICROPHONE);
        }
    }

    fn take_sound(&mut self, now: Duration, audible: bool) {
        loop {
            let Some(microphone) = &self.microphone else {
                return;
            };
            match microphone.sound.try_recv() {
                Ok(Caught::Sound(piece)) => {
                    self.gone = 0;
                    self.piece(&piece, now, audible);
                }
                Ok(Caught::Gone) => return self.lost(now),
                Err(_) => return,
            }
        }
    }

    fn piece(&mut self, piece: &[f32], now: Duration, audible: bool) {
        self.level = loudness(piece);
        if let Some(held) = &mut self.held {
            held.sound.extend_from_slice(piece);
            if held.sound.len() >= LONGEST_HELD {
                held.until = Some(now);
            }
            return;
        }
        if self.learning.is_some() {
            return self.read_aloud(piece, audible);
        }
        self.recent.extend(piece);
        let extra = self.recent.len().saturating_sub(RECENT);
        self.recent.drain(..extra);

        let step = self.splitter.push(piece);
        if step == Some(Step::Began) {
            let how = How {
                held: false,
                follow: self.follow.is_some() && !self.active(audible),
                over: audible,
                began: now,
            };
            self.speaking = Some(Speaking {
                how,
                early: None,
                alone: 0,
            });
        }
        if let Some(speaking) = &mut self.speaking {
            speaking.how.over |= audible;
            speaking.alone = if audible {
                0
            } else {
                speaking.alone + piece.len()
            };
        }
        match step {
            Some(Step::Pause) => {
                let alone = self.alone();
                let id = self.write_and_check(alone);
                if let Some(speaking) = &mut self.speaking {
                    speaking.early = Some((id, None));
                }
            }
            Some(Step::GoesOn) => self.cancel_early(),
            Some(Step::Nothing) => {
                self.cancel_early();
                self.speaking = None;
            }
            Some(Step::End) => {
                let alone = self.alone();
                let Some(speaking) = self.speaking.take() else {
                    return;
                };
                match speaking.early {
                    Some((id, Some(text))) => self.heard(text, speaking.how, id, now),
                    Some((id, None)) => self.waiting.push((id, speaking.how)),
                    None => {
                        let id = self.write_and_check(alone);
                        self.waiting.push((id, speaking.how));
                    }
                }
            }
            Some(Step::Began) | None => {}
        }
    }

    /// A sentence is read aloud, so Mikuda learns the voice.
    fn read_aloud(&mut self, piece: &[f32], audible: bool) {
        // Its own voice, as when a timer rings, is not the user's.
        if audible || self.reading.is_some() {
            self.splitter.forget();
        } else if self.splitter.push(piece) == Some(Step::End) {
            let sound = spoken(self.splitter.sound()).to_vec();
            if self.switches.id.long_enough(&sound) {
                self.count += 1;
                let id = self.count;
                self.reading = Some(id);
                let _ = self.checks.send(Check::Look { id, sound });
            }
        }
    }

    /// How much of the end of this sentence came after Mikuda's own voice,
    /// if it talked at the same time and that is enough to know a voice by.
    fn alone(&self) -> Option<usize> {
        let speaking = self.speaking.as_ref()?;
        (speaking.how.over && speaking.alone >= ALONE).then_some(speaking.alone)
    }

    /// Find out what was said and, at the same time, whose voice it is.
    fn write_and_check(&mut self, alone: Option<usize>) -> u64 {
        let sound = self.splitter.sound().to_vec();
        let voice = self.switches.id.on().then(|| {
            let from = alone.map_or(0, |alone| sound.len().saturating_sub(alone));
            spoken(&sound[from..]).to_vec()
        });
        let id = self.write(sound);
        if let Some(sound) = voice {
            let _ = self.checks.send(Check::Look { id, sound });
        }
        id
    }

    /// Send sound off to become text.
    fn write(&mut self, sound: Vec<f32>) -> u64 {
        self.count += 1;
        let windows = self.system.windows();
        let hint = hint(windows.into_iter().map(|window| window.app));
        let id = self.count;
        let _ = self.jobs.send(Job::Write { id, sound, hint });
        id
    }

    fn cancel_early(&mut self) {
        if let Some(speaking) = &mut self.speaking
            && let Some((id, None)) = speaking.early.take()
        {
            let mut unwanted = self.unwanted.lock().unwrap_or_else(|e| e.into_inner());
            unwanted.push(id);
        }
    }

    /// The key was let go, and the last word is in.
    fn let_go(&mut self, now: Duration) {
        let Some(held) = self.held.take() else {
            return;
        };
        if !has_speech(&held.sound) {
            self.panel.tell(wording::HEARD_NOTHING);
            return;
        }
        let id = self.write(held.sound);
        let how = How {
            held: true,
            began: now,
            ..How::default()
        };
        self.waiting.push((id, how));
    }

    fn text(&mut self, id: u64, text: Result<String, &'static str>, now: Duration) {
        if self.look == Some(id) {
            self.look = None;
            if let Ok(text) = text {
                self.cut_in(&text);
            }
        } else if let Some(at) = self.waiting.iter().position(|(other, _)| *other == id) {
            let (_, how) = self.waiting.remove(at);
            self.heard(text, how, id, now);
        } else if let Some(Speaking {
            early: Some((other, early)),
            ..
        }) = &mut self.speaking
            && *other == id
        {
            *early = Some(text);
        }
    }

    /// Decide what whole words mean. Anyone may say "stop" and "bye", but with
    /// Voice ID a request needs the user's voice. With the talk key it does
    /// not: whoever holds it could type as well.
    fn heard(&mut self, text: Result<String, &'static str>, how: How, id: u64, now: Duration) {
        let text = match text {
            Ok(text) => text,
            Err(why) => return self.panel.tell(why),
        };
        let busy = self.stoppable();
        let own = self.mouth.as_ref().map(|mouth| mouth.own());
        let own = own.unwrap_or_default();
        let armed = self.ears.armed_until;
        let meant = self.ears.hear(&text, how, busy, &own, now);
        if matches!(meant, Some(heard::Voice::Command(_))) && !how.held && self.switches.id.on() {
            let verdict = self.verdict(id);
            if verdict != Some(Verdict::Mine) {
                // Another voice does not use up the user's turn.
                self.ears.armed_until = armed;
            }
            match verdict {
                Some(Verdict::Mine) => {}
                Some(verdict) => {
                    let called = armed.is_some_and(|until| how.began < until);
                    return self.refuse(verdict, called || heard::named(&text));
                }
                None => {
                    self.unchecked.push(Unchecked {
                        id,
                        text,
                        how,
                        since: now,
                    });
                    return;
                }
            }
        }
        match meant {
            Some(heard::Voice::Command(request)) => self.request(request, now),
            Some(heard::Voice::Listening) => {
                self.quiet();
                if let Some(mouth) = &self.mouth {
                    mouth.warm();
                }
                if !self.wake {
                    // The microphone closes with the key.
                    self.ears.armed_until = None;
                }
            }
            Some(heard::Voice::Stop) => self.stop(busy),
            Some(heard::Voice::Bye) => {
                self.quiet();
                self.follow = None;
                self.ears.armed_until = None;
            }
            None if how.held => self.panel.tell(wording::HEARD_NOTHING),
            None => {}
        }
    }

    fn request(&mut self, request: String, now: Duration) {
        self.quiet();
        if let Some(mouth) = &self.mouth {
            mouth.warm();
        }
        // A new request changes course: the action in progress finishes,
        // then the old work ends. It also counts as resuming.
        if self.busy() {
            use crate::guard::Display;
            self.panel.step(wording::CHANGING);
        }
        self.guard.change_course();
        self.listening = false;
        self.asked = Some(now);
        self.follow = self.wake.then_some(now + FOLLOW);
        let _ = self.ask.send(request);
    }

    fn quiet(&self) {
        if let Some(mouth) = &self.mouth {
            mouth.cut();
        }
    }

    fn stop(&mut self, busy: bool) {
        self.quiet();
        self.follow = None;
        if busy {
            self.guard.stop();
        }
    }

    /// While Mikuda talks, its own voice hides where sentences begin and end.
    /// So the last moments are looked through, again and again.
    fn look_for_stop(&mut self, now: Duration, audible: bool) {
        let due = now.saturating_sub(self.looked) >= LOOK;
        let taken = self.held.is_some() || self.learning.is_some();
        if !audible || !due || self.look.is_some() || taken || !self.wake {
            return;
        }
        self.looked = now;
        let recent: Vec<f32> = self.recent.iter().copied().collect();
        // With headphones it is silent here.
        if has_speech(&recent) {
            self.look = Some(self.write(recent));
        }
    }

    fn cut_in(&mut self, text: &str) {
        let Some(mouth) = &self.mouth else { return };
        if !mouth.busy() {
            return;
        }
        match cut_in(text, &mouth.own()) {
            Some(Cut::Stop) => self.stop(self.stoppable()),
            Some(Cut::Quiet) => self.quiet(),
            Some(Cut::Name) => {
                self.quiet();
                // What came before the name is our own voice.
                self.splitter.keep_last(RECENT);
            }
            None => {}
        }
    }

    /// Whether Mikuda works or talks, so it is not the user's turn.
    fn active(&self, audible: bool) -> bool {
        let now = self.system.now();
        audible
            || self.busy()
            || self.mouth.as_ref().is_some_and(|mouth| mouth.busy())
            || self
                .asked
                .is_some_and(|at| now.saturating_sub(at) < HANDED_OVER)
    }

    fn show(&mut self, now: Duration, audible: bool) {
        let state = self.guard.state();
        let hearing =
            self.splitter.talking() || !self.waiting.is_empty() || !self.unchecked.is_empty();
        let paused = matches!(state, State::Paused | State::Stopped);
        let active = self.active(audible);
        let follow = follow_up(&mut self.follow, now, active, paused, hearing);
        if !hearing && self.ears.armed_until.is_some_and(|until| now >= until) {
            self.ears.armed_until = None;
        }
        let armed = self.ears.armed_until.is_some();
        // Only once sound really arrives: before that, words would be lost.
        let held = self.held.as_ref().is_some_and(|h| !h.sound.is_empty());
        let learning = self.switches.id.learning();
        let wanted = held || armed || follow || learning;
        if wanted && !self.listening {
            self.listening = self.guard.listen(true);
        } else if !wanted && self.listening {
            self.listening = self.guard.listen(false);
        }
        let shown = held || ((armed || follow || learning) && self.splitter.talking());
        self.panel
            .hearing(shown.then_some((self.level * 500.0).min(100.0) as u8));
    }
}

/// Voice, running beside everything else.
pub struct Running {
    over: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
    mouth: Option<Arc<Mouth>>,
    controls: Arc<Controls>,
}

impl Running {
    /// A typed request is on its way, so an answer is too.
    pub fn warm(&self) {
        if let Some(mouth) = &self.mouth {
            mouth.warm();
        }
    }

    pub fn controls(&self) -> &Arc<Controls> {
        &self.controls
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
        if let Some(mouth) = &self.mouth {
            mouth.close();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Start hearing and speaking. Mikuda also works without it.
pub fn start(
    system: &Arc<dyn System>,
    guard: &Arc<Guard>,
    panel: &Panel,
    ask: Sender<String>,
) -> Result<Running, String> {
    if let Some(why) = missing(&**system) {
        return Err(why);
    }
    let settings = Settings::saved(&**system);
    let (ears, voice) = ears_file(&**system)
        .zip(voice_folder(&**system))
        .ok_or("Voice is not built on this system yet.")?;

    let mut mouth = None;
    // Made even when speaking is off, so it can be turned on. It loads the
    // voice only when it first speaks.
    if let Some(speaker) = system.speaker()
        && let Ok(us) = std::env::current_exe()
    {
        let ours = Mouth::new(system.clone(), speaker);
        ours.mute(!settings.speak);
        let kokoro = Kokoro::new(system.clone(), us, voice, settings.boy);
        mouth::start(&ours, Voices::new(system.clone(), kokoro, settings.boy));
        panel.speak_with(ours.clone());
        mouth = Some(ours);
    }

    let (press, keys) = channel();
    let key = TalkKey::read(&settings.key).ok_or("The talk key is not a key I know.")?;
    if let Err(why) = system.talk_key(key, press.clone()) {
        eprintln!("{why} Choose another one: mikuda voice key ctrl+alt+m");
        panel.tell(wording::NO_KEY);
    }

    let (jobs, work) = channel();
    let (give, texts) = channel();
    let unwanted = Unwanted::default();
    {
        let (system, unwanted) = (system.clone(), unwanted.clone());
        thread::spawn(move || whisper::run(&system, &ears, &work, &give, &unwanted));
    }
    let (checks, to_check) = channel();
    let (print, prints) = channel();
    if let Ok(us) = std::env::current_exe()
        && let Some(folder) = voice_folder(&**system)
    {
        let mut judge = Apart::new(system.clone(), us, folder);
        thread::spawn(move || who::run(&mut judge, &to_check, &print));
    }
    if settings.wake {
        let _ = jobs.send(Job::Warm);
    }

    let over = Arc::new(AtomicBool::new(false));
    let mut ours = Voice::new(
        system.clone(),
        guard.clone(),
        panel.clone(),
        mouth.clone(),
        settings.wake,
        (keys, ask, jobs, texts, unwanted),
        (checks, prints),
    );
    let controls = Arc::new(Controls {
        wake: AtomicBool::new(settings.wake),
        speak: AtomicBool::new(settings.speak),
        talk: Mutex::new(Some(press)),
        can_speak: mouth.is_some(),
        id: VoiceId::load(system.clone()),
    });
    ours.switches = controls.clone();
    let (end, clock) = (over.clone(), system.clone());
    let thread = thread::spawn(move || {
        while !end.load(Ordering::Relaxed) {
            ours.tick();
            clock.sleep(Duration::from_millis(10));
        }
    });
    Ok(Running {
        over,
        thread: Some(thread),
        mouth,
        controls,
    })
}

/// The talk key, requests, sound that becomes text, and the text.
type Ends = (
    Receiver<bool>,
    Sender<String>,
    Sender<Job>,
    Receiver<Text>,
    Unwanted,
);

impl Voice {
    fn new(
        system: Arc<dyn System>,
        guard: Arc<Guard>,
        panel: Panel,
        mouth: Option<Arc<Mouth>>,
        wake: bool,
        (keys, ask, jobs, texts, unwanted): Ends,
        (checks, prints): (Sender<Check>, Receiver<Print>),
    ) -> Self {
        let id = VoiceId::load(system.clone());
        Self {
            again: system.now(),
            looked: system.now(),
            system,
            guard,
            panel,
            mouth,
            wake,
            switches: Arc::new(Controls {
                wake: AtomicBool::new(wake),
                speak: AtomicBool::new(true),
                talk: Mutex::new(None),
                can_speak: false,
                id,
            }),
            keys,
            ask,
            jobs,
            texts,
            unwanted,
            checks,
            prints,
            checking: false,
            verdicts: VecDeque::new(),
            unchecked: Vec::new(),
            learning: None,
            reading: None,
            microphone: None,
            gone: 0,
            held: None,
            ears: Ears::default(),
            splitter: Splitter::default(),
            speaking: None,
            waiting: Vec::new(),
            count: 0,
            follow: None,
            recent: VecDeque::new(),
            look: None,
            asked: None,
            listening: false,
            level: 0.0,
        }
    }
}
