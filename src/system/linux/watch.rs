//! Watching the user's own mouse and keys, on a thread that does nothing
//! else. XI2 raw events say which device each event came from: a real
//! hand, or the test extension's virtual device. Mikuda counts its own
//! events before sending them, so its own are known from another
//! program's; anything unknown counts as the user, never the other way.
//!
//! For keys only "Esc" or "some other key" is kept. Never which key. The
//! one exception is Tab, and only while a question waits for it: then the
//! watcher grabs it, so the app in front never gets that one press.

use std::{
    collections::HashSet,
    sync::{
        Mutex, MutexGuard, OnceLock,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xinput::{ConnectionExt as _, EventMask, XIEventMask},
        xproto::{ConnectionExt as _, GrabMode, ModMask},
    },
    rust_connection::RustConnection,
};

use super::{screen, session};
use crate::{
    guard::{Event as GuardEvent, Hand, Inbox, Whose},
    system::{System, Touch},
};

/// We sent something and saw none of it for this long: the watcher is gone.
const DEAF: Duration = Duration::from_millis(500);

static INBOX: OnceLock<Inbox> = OnceLock::new();
static THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
static UNSEEN: Mutex<Option<Instant>> = Mutex::new(None);
/// Events Mikuda has sent that the watcher has not seen yet.
static EXPECTED: std::sync::LazyLock<Mutex<(u32, Instant)>> =
    std::sync::LazyLock::new(|| Mutex::new((0, Instant::now())));

fn unseen() -> MutexGuard<'static, Option<Instant>> {
    UNSEEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called before we send, so that not seeing it can be noticed, and so
/// that seeing it is known to be ours.
pub fn expect_ours() {
    unseen().get_or_insert_with(Instant::now);
    let mut expected = EXPECTED.lock().unwrap_or_else(|e| e.into_inner());
    if expected.1.elapsed() > Duration::from_secs(1) {
        expected.0 = 0;
    }
    expected.0 += 1;
    expected.1 = Instant::now();
}

/// Whether this synthetic event is one of ours. Each of ours is counted
/// once, before it is sent; a synthetic event nobody counted belongs to
/// some other program.
fn ours() -> bool {
    let mut expected = EXPECTED.lock().unwrap_or_else(|e| e.into_inner());
    if expected.0 > 0 && expected.1.elapsed() <= Duration::from_secs(1) {
        expected.0 -= 1;
        *unseen() = None;
        true
    } else {
        expected.0 = 0;
        false
    }
}

pub fn alive() -> bool {
    let running = THREAD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|thread| !thread.is_finished());
    running && unseen().is_none_or(|since| since.elapsed() < DEAF)
}

enum Asked {
    Tab(Option<(Duration, Duration)>, Sender<bool>),
}

static ASKS: Mutex<Option<Sender<Asked>>> = Mutex::new(None);

pub fn watch_tab(when: Option<(Duration, Duration)>) -> bool {
    let asks = ASKS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(send) = asks.as_ref() else {
        return false;
    };
    let (done, answer) = mpsc::channel();
    send.send(Asked::Tab(when, done)).is_ok()
        && answer.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

fn tell(from: Whose, what: Hand) {
    if let Some(inbox) = INBOX.get() {
        inbox.push(GuardEvent::Hand {
            from,
            what,
            at: super::Linux.now(),
        });
    }
}

/// The virtual devices the test extension sends through.
fn synthetic_devices(conn: &RustConnection) -> HashSet<u16> {
    let Ok(cookie) = conn.xinput_xi_query_device(0_u16) else {
        return HashSet::new();
    };
    let Ok(reply) = cookie.reply() else {
        return HashSet::new();
    };
    reply
        .infos
        .iter()
        .filter(|info| String::from_utf8_lossy(&info.name).contains("XTEST"))
        .map(|info| info.deviceid)
        .collect()
}

fn esc_keycode(conn: &RustConnection) -> Option<u8> {
    let setup = conn.setup();
    let reply = conn
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)
        .ok()?
        .reply()
        .ok()?;
    let per = usize::from(reply.keysyms_per_keycode);
    reply
        .keysyms
        .chunks(per.max(1))
        .position(|levels| levels.first() == Some(&0xff1b))
        .map(|at| setup.min_keycode + at as u8)
}

fn tab_keycode(conn: &RustConnection) -> Option<u8> {
    let setup = conn.setup();
    let reply = conn
        .get_keyboard_mapping(setup.min_keycode, setup.max_keycode - setup.min_keycode + 1)
        .ok()?
        .reply()
        .ok()?;
    let per = usize::from(reply.keysyms_per_keycode);
    reply
        .keysyms
        .chunks(per.max(1))
        .position(|levels| levels.first() == Some(&0xff09))
        .map(|at| setup.min_keycode + at as u8)
}

/// Grab or let go of Tab alone (with Caps Lock and Num Lock either way).
/// A Tab with Shift, Ctrl or Alt is never grabbed: it is the app's.
fn grab_tab(conn: &RustConnection, screen: usize, keycode: u8, on: bool) -> bool {
    let root = screen::root(conn, screen);
    let mut done = true;
    for modifiers in [
        ModMask::default(),
        ModMask::LOCK,
        ModMask::M2,
        ModMask::LOCK | ModMask::M2,
    ] {
        let asked = if on {
            conn.grab_key(
                false,
                root,
                modifiers,
                keycode,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
            )
            .map(|_| ())
        } else {
            conn.ungrab_key(keycode, root, modifiers).map(|_| ())
        };
        done &= asked.is_ok();
    }
    done && conn.flush().is_ok()
}

/// Where the pointer is, and whether it is on one of Mikuda's windows.
fn press_place(conn: &RustConnection, screen: usize) -> (bool, (i32, i32)) {
    let Ok(reply) = conn
        .query_pointer(screen::root(conn, screen))
        .map(|cookie| cookie.reply())
    else {
        return (false, (0, 0));
    };
    let Ok(reply) = reply else {
        return (false, (0, 0));
    };
    let at = (i32::from(reply.root_x), i32::from(reply.root_y));
    let mut window = reply.child;
    // Walk up to the window the window manager knows, a few steps at most.
    for _ in 0..8 {
        if window == 0 {
            return (false, at);
        }
        let ours = screen::property(
            conn,
            window,
            "_NET_WM_PID",
            u32::from(x11rb::protocol::xproto::AtomEnum::CARDINAL),
        )
        .and_then(|bytes| {
            bytes
                .get(..4)
                .map(|four| u32::from_ne_bytes(four.try_into().unwrap()))
        })
        .is_some_and(|pid| pid == std::process::id());
        if ours {
            return (true, at);
        }
        let Ok(tree) = conn.query_tree(window).map(|cookie| cookie.reply()) else {
            return (false, at);
        };
        let Ok(tree) = tree else {
            return (false, at);
        };
        if tree.parent == screen::root(conn, screen) {
            return (false, at);
        }
        window = tree.parent;
    }
    (false, at)
}

fn run(inbox_ready: Sender<bool>, asks: Receiver<Asked>) {
    let Ok((conn, screen)) = session::connect() else {
        let _ = inbox_ready.send(false);
        return;
    };
    // XI2 must answer, and say which devices are synthetic.
    let version = conn
        .xinput_xi_query_version(2, 0)
        .ok()
        .and_then(|cookie| cookie.reply().ok());
    let synthetic = synthetic_devices(&conn);
    let mask = EventMask {
        deviceid: 1, // all master devices
        mask: vec![
            XIEventMask::RAW_KEY_PRESS
                | XIEventMask::RAW_KEY_RELEASE
                | XIEventMask::RAW_BUTTON_PRESS
                | XIEventMask::RAW_BUTTON_RELEASE
                | XIEventMask::RAW_MOTION
                | XIEventMask::DEVICE_CHANGED,
        ],
    };
    let selected = version.is_some()
        && !synthetic.is_empty()
        && conn
            .xinput_xi_select_events(screen::root(&conn, screen), &[mask])
            .is_ok()
        && conn.flush().is_ok();
    let _ = inbox_ready.send(selected);
    if !selected {
        return;
    }
    let esc = esc_keycode(&conn);
    let tab = tab_keycode(&conn);
    let mut synthetic = synthetic;
    let mut tab_when: Option<(Duration, Duration)> = None;
    let mut tab_held = false;
    // A grabbed Tab does not say whose hand pressed it; the raw event
    // for the same press does. The answer waits a moment for that.
    let mut tab_pending: Option<Instant> = None;
    let mut tab_raw_synthetic: Option<Instant> = None;
    loop {
        while let Ok(Asked::Tab(when, done)) = asks.try_recv() {
            let ok = match (when, tab) {
                (Some(_), Some(keycode)) => grab_tab(&conn, screen, keycode, true),
                (None, Some(keycode)) => grab_tab(&conn, screen, keycode, false),
                _ => false,
            };
            if ok {
                tab_when = when;
                if when.is_none() {
                    tab_held = false;
                }
            }
            let _ = done.send(ok);
        }
        if let Some(since) = tab_pending
            && since.elapsed() > Duration::from_millis(50)
        {
            tab_pending = None;
            let synthetic =
                tab_raw_synthetic.is_some_and(|at| at.elapsed() < Duration::from_millis(200));
            if synthetic {
                tell(Whose::Program, Hand::Key);
            } else {
                tell(Whose::User, Hand::Tab);
            }
        }
        let event = match conn.poll_for_event() {
            Ok(Some(event)) => event,
            Ok(None) => {
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(_) => {
                if let Some(inbox) = INBOX.get() {
                    inbox.push(GuardEvent::Lost);
                }
                return;
            }
        };
        match event {
            Event::XinputDeviceChanged(_) => {
                synthetic = synthetic_devices(&conn);
            }
            Event::XinputRawKeyPress(raw) => {
                let from = whose(&synthetic, raw.sourceid);
                if from != Whose::User {
                    note_synthetic(raw.detail);
                }
                if from == Whose::Mikuda {
                    continue;
                }
                if Some(raw.detail as u8) == tab && tab_when.is_some() {
                    // The grabbed press will answer for this one.
                    if from == Whose::Program {
                        tab_raw_synthetic = Some(Instant::now());
                        if tab_pending.take().is_some() {
                            tell(Whose::Program, Hand::Key);
                        }
                    }
                    continue;
                }
                if Some(raw.detail as u8) == esc {
                    tell(from, Hand::EscDown);
                } else {
                    tell(from, Hand::Key);
                }
            }
            Event::XinputRawKeyRelease(raw) => {
                // Releases are not counted: the server does not report
                // every synthetic release, so they cannot be matched.
                let from = if synthetic.contains(&raw.sourceid) {
                    Whose::Program
                } else {
                    Whose::User
                };
                if from != Whose::Mikuda && Some(raw.detail as u8) == esc {
                    tell(from, Hand::EscUp);
                }
            }
            Event::XinputRawButtonPress(raw) => {
                let from = whose(&synthetic, raw.sourceid);
                if from == Whose::Mikuda {
                    continue;
                }
                if (4..=7).contains(&raw.detail) {
                    tell(from, Hand::Scroll);
                } else {
                    let (on_mikuda, at) = press_place(&conn, screen);
                    if raw.detail == 1 && on_mikuda {
                        touch(true, at.0, at.1, from);
                    }
                    tell(from, Hand::Press { on_mikuda, at });
                }
            }
            Event::XinputRawButtonRelease(raw) => {
                if raw.detail == 1 {
                    let from = if synthetic.contains(&raw.sourceid) {
                        Whose::Program
                    } else {
                        Whose::User
                    };
                    let (_, at) = press_place(&conn, screen);
                    touch(false, at.0, at.1, from);
                }
            }
            Event::XinputRawMotion(raw) => {
                let from = whose(&synthetic, raw.sourceid);
                if from == Whose::Mikuda {
                    continue;
                }
                let axis = |at: usize| {
                    raw.axisvalues
                        .get(at)
                        .map(|value| value.integral)
                        .unwrap_or(0)
                };
                let (dx, dy) = (axis(0), axis(1));
                if dx != 0 || dy != 0 {
                    tell(from, Hand::Move { dx, dy });
                }
            }
            // The grabbed Tab arrives as a plain key press on this
            // connection, and the app in front never sees it.
            Event::KeyPress(key) if Some(key.detail) == tab => {
                let now = super::Linux.now();
                let open = tab_when.is_some_and(|(from, until)| now >= from && now < until);
                if open && !tab_held {
                    // Alone means nothing else held. Tab itself is down by
                    // now, so hands_down alone cannot say; the modifiers
                    // in the event can.
                    use x11rb::protocol::xproto::KeyButMask;
                    let alone = !key.state.contains(KeyButMask::SHIFT)
                        && !key.state.contains(KeyButMask::CONTROL)
                        && !key.state.contains(KeyButMask::MOD1)
                        && !key.state.contains(KeyButMask::MOD4);
                    if alone {
                        tab_when = None;
                        tab_held = true;
                        tab_pending = Some(Instant::now());
                    }
                }
            }
            Event::KeyRelease(key) if Some(key.detail) == tab => {
                tab_held = false;
            }
            _ => {}
        }
    }
}

/// Whose a raw event was. Synthetic and counted: ours. Synthetic and not
/// counted: another program's. Anything else: the user's own hand.
fn whose(synthetic: &HashSet<u16>, source: u16) -> Whose {
    if synthetic.contains(&source) {
        if ours() {
            Whose::Mikuda
        } else {
            Whose::Program
        }
    } else {
        Whose::User
    }
}

/// Returns only once the watcher really runs.
pub fn start(inbox: Inbox) -> Result<(), String> {
    let failed = || "I could not start watching your mouse and keyboard.".to_string();
    if INBOX.get().is_none() {
        INBOX.set(inbox).map_err(|_| failed())?;
    }
    if alive() {
        return Ok(());
    }
    let (ready, started) = mpsc::channel();
    let (ask_send, ask_receive) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("watcher".into())
        .spawn(move || run(ready, ask_receive))
        .map_err(|_| failed())?;
    *THREAD.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread);
    *ASKS.lock().unwrap_or_else(|e| e.into_inner()) = Some(ask_send);
    match started.recv_timeout(Duration::from_secs(2)) {
        Ok(true) => Ok(()),
        _ => Err(failed()),
    }
}

/// Clicks on Mikuda, for its own windows. Taken from the watcher, which
/// knows whose hand it was, and not from window messages.
static TOUCHES: Mutex<Vec<Touch>> = Mutex::new(Vec::new());

pub fn touches() -> Vec<Touch> {
    std::mem::take(&mut *TOUCHES.lock().unwrap_or_else(|e| e.into_inner()))
}

fn touch(down: bool, x: i32, y: i32, from: Whose) {
    let mut list = TOUCHES.lock().unwrap_or_else(|e| e.into_inner());
    if list.len() < 64 {
        list.push(Touch { down, x, y, from });
    }
}

/// The last synthetic key press, so the text box can tell a program's
/// Enter from the user's.
static LAST_SYNTHETIC: Mutex<Option<(u32, Instant)>> = Mutex::new(None);

pub fn was_synthetic(keycode: u32) -> bool {
    LAST_SYNTHETIC
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|(code, at)| code == keycode && at.elapsed() < Duration::from_millis(1500))
}

fn note_synthetic(keycode: u32) {
    *LAST_SYNTHETIC.lock().unwrap_or_else(|e| e.into_inner()) = Some((keycode, Instant::now()));
}
