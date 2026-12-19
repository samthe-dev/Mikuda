//! Tried on a real X11 desktop, or a pretend one: Xvfb with a window
//! manager. Ignored in the normal run, since most machines that build
//! Mikuda have no desktop to try on:
//!
//! ```text
//! Xvfb :99 -screen 0 1280x800x24 & DISPLAY=:99 openbox &
//! DISPLAY=:99 cargo test linux_desktop -- --ignored
//! ```

use std::{thread, time::Duration};

use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT,
    connection::Connection,
    protocol::{
        Event,
        xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, WindowClass},
    },
    wrapper::ConnectionExt as _,
};

use super::{Linux, screen, session};
use crate::system::{Launch, System, WindowAction};

#[test]
#[ignore = "needs an X11 desktop with a window manager"]
fn linux_desktop_sees_and_opens() {
    assert_eq!(session::session(), session::Session::X11);
    let system = Linux;

    // A red window of our own, with a name the list can find.
    let (conn, screen_num) = session::connect().unwrap();
    let root = screen::root(&conn, screen_num);
    let window = conn.generate_id().unwrap();
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        100,
        100,
        300,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .background_pixel(0xff0000)
            .event_mask(EventMask::EXPOSURE),
    )
    .unwrap();
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"Mikuda Linux Probe",
    )
    .unwrap();
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"mikuda-probe\0MikudaProbe\0",
    )
    .unwrap();
    if let Some(pid) = screen::atom(&conn, "_NET_WM_PID") {
        conn.change_property32(
            PropMode::REPLACE,
            window,
            pid,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        )
        .unwrap();
    }
    // A real app says it can be asked to close politely.
    if let (Some(protocols), Some(delete)) = (
        screen::atom(&conn, "WM_PROTOCOLS"),
        screen::atom(&conn, "WM_DELETE_WINDOW"),
    ) {
        conn.change_property32(
            PropMode::REPLACE,
            window,
            protocols,
            AtomEnum::ATOM,
            &[delete],
        )
        .unwrap();
    }
    conn.map_window(window).unwrap();
    conn.flush().unwrap();
    thread::sleep(Duration::from_millis(600));

    // Monitors and a picture with our red window in it.
    let monitors = system.monitors().unwrap();
    assert!(!monitors.is_empty());
    let monitor = &monitors[0];
    let picture = system.capture(monitor).unwrap();
    assert_eq!(picture.width, monitor.area.width);
    assert_eq!(picture.height, monitor.area.height);
    // The window manager chooses where it lands; ask where that was.
    let placed = screen::area(&conn, screen_num, window).unwrap();
    let (x, y) = (
        placed.x + placed.width / 2 - monitor.area.x,
        placed.y + placed.height / 2 - monitor.area.y,
    );
    let at = ((y * picture.width + x) * 4) as usize;
    assert_eq!(
        &picture.pixels[at..at + 4],
        &[0, 0, 255, 255],
        "the red window, blue-green-red"
    );

    // The window list finds it, and showing it puts it in front.
    let windows = system.windows();
    let ours = windows
        .iter()
        .find(|open| open.title == "Mikuda Linux Probe")
        .expect("our window is listed");
    assert_eq!(ours.app, "mikudaprobe");
    assert!(system.window(WindowAction::Show, &ours.id));
    thread::sleep(Duration::from_millis(600));
    let front = system.front().expect("a front window");
    assert_eq!(front.id, ours.id);
    assert!(system.is_ours(&front));

    // The pointer is somewhere on the desktop.
    let (px, py) = system.pointer();
    assert!(px >= 0 && py >= 0);

    // Copying Bangla, and another program pasting it back.
    system.copy("বাংলা clipboard পরীক্ষা").unwrap();
    let (other, other_screen) = session::connect().unwrap();
    let reader = other.generate_id().unwrap();
    other
        .create_window(
            COPY_DEPTH_FROM_PARENT,
            reader,
            screen::root(&other, other_screen),
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            COPY_FROM_PARENT,
            &CreateWindowAux::new(),
        )
        .unwrap();
    let clipboard = screen::atom(&other, "CLIPBOARD").unwrap();
    let utf8 = screen::atom(&other, "UTF8_STRING").unwrap();
    let wanted = screen::atom(&other, "MIKUDA_PROBE").unwrap();
    other
        .convert_selection(reader, clipboard, utf8, wanted, x11rb::CURRENT_TIME)
        .unwrap();
    other.flush().unwrap();
    let mut pasted = None;
    for _ in 0..50 {
        if let Ok(Some(Event::SelectionNotify(notice))) = other.poll_for_event() {
            if notice.property != u32::from(AtomEnum::NONE) {
                pasted = screen::property(&other, reader, "MIKUDA_PROBE", utf8)
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            }
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(pasted.as_deref(), Some("বাংলা clipboard পরীক্ষা"));

    // Opening what is not there is refused in words, not a crash.
    assert!(
        system
            .open(&Launch::App("no such app anywhere".into()))
            .is_err()
    );
    assert!(
        system
            .open(&Launch::Website("file:///etc/passwd".into()))
            .is_err()
    );

    // Closing asks the app; ours answers by going away, as a real app does.
    assert!(system.window(WindowAction::Show, &ours.id));
    thread::sleep(Duration::from_millis(300));
    while let Ok(Some(_)) = conn.poll_for_event() {}
    assert!(system.window(WindowAction::Close, &ours.id));
    for round in 0..200 {
        if round > 0 && round % 25 == 0 {
            // Ask again, in case an ask raced the window manager.
            assert!(system.window(WindowAction::Close, &ours.id));
        }
        let mut gone = false;
        while let Ok(Some(event)) = conn.poll_for_event() {
            if let Event::ClientMessage(message) = event {
                let delete = screen::atom(&conn, "WM_DELETE_WINDOW").unwrap();
                if message.data.as_data32()[0] == delete {
                    conn.destroy_window(window).unwrap();
                    conn.flush().unwrap();
                    gone = true;
                }
            }
        }
        if gone {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(600));
    assert!(
        system
            .windows()
            .iter()
            .all(|open| open.title != "Mikuda Linux Probe"),
        "windows left: {:?}",
        system.windows()
    );
}

#[test]
#[ignore = "needs an X11 desktop with a window manager"]
fn linux_desktop_hands_and_watch() {
    use crate::{
        guard::{Event as GuardEvent, Hand, Inbox, Whose},
        input::{Button, Input, Key},
    };
    assert_eq!(session::session(), session::Session::X11);
    let system = Linux;
    let inbox = Inbox::default();
    system.watch(inbox.clone()).unwrap();
    assert!(system.watching());

    // A window that hears keys and clicks, brought to the front.
    let (conn, screen_num) = session::connect().unwrap();
    let root = screen::root(&conn, screen_num);
    let window = conn.generate_id().unwrap();
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        root,
        100,
        100,
        300,
        200,
        0,
        WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &CreateWindowAux::new().event_mask(
            EventMask::KEY_PRESS
                | EventMask::BUTTON_PRESS
                | EventMask::POINTER_MOTION
                | EventMask::EXPOSURE,
        ),
    )
    .unwrap();
    conn.change_property8(
        PropMode::REPLACE,
        window,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"Mikuda Hands Probe",
    )
    .unwrap();
    conn.map_window(window).unwrap();
    conn.flush().unwrap();
    thread::sleep(Duration::from_millis(600));
    assert!(system.window(WindowAction::Show, &window.to_string()));
    thread::sleep(Duration::from_millis(400));
    let placed = screen::area(&conn, screen_num, window).unwrap();
    let (cx, cy) = (placed.x + placed.width / 2, placed.y + placed.height / 2);

    // Mikuda's own hands: move, click, type a letter and a Bangla one.
    inbox.take();
    system.send(Input::MoveTo(cx, cy)).unwrap();
    system.send(Input::ButtonDown(Button::Left)).unwrap();
    system.send(Input::ButtonUp(Button::Left)).unwrap();
    system.send(Input::Text('a')).unwrap();
    system.send(Input::Text('ব')).unwrap();
    system.send(Input::Scroll(-2)).unwrap();
    thread::sleep(Duration::from_millis(500));

    let mut heard = Vec::new();
    while let Ok(Some(event)) = conn.poll_for_event() {
        heard.push(event);
    }
    assert!(
        heard
            .iter()
            .any(|event| matches!(event, Event::ButtonPress(b) if b.detail == 1)),
        "the click reached the window: {heard:?}"
    );
    assert!(
        heard
            .iter()
            .any(|event| matches!(event, Event::ButtonPress(b) if b.detail == 5)),
        "the scroll reached the window"
    );
    let keys = heard
        .iter()
        .filter(|event| matches!(event, Event::KeyPress(_)))
        .count();
    assert_eq!(keys, 2, "both letters reached the window: {heard:?}");

    // None of Mikuda's own input was reported as a hand.
    let reported = inbox.take();
    assert!(
        reported.is_empty(),
        "our own input is not a hand: {reported:?}"
    );
    assert!(system.watching());

    // Another program's synthetic input is a program, not the user.
    let (other, other_screen) = session::connect().unwrap();
    use x11rb::protocol::xtest::ConnectionExt as _;
    other
        .xtest_fake_input(
            x11rb::protocol::xproto::KEY_PRESS_EVENT,
            38, // 'a' on the usual layout
            x11rb::CURRENT_TIME,
            screen::root(&other, other_screen),
            0,
            0,
            0,
        )
        .unwrap();
    other
        .xtest_fake_input(
            x11rb::protocol::xproto::KEY_RELEASE_EVENT,
            38,
            x11rb::CURRENT_TIME,
            screen::root(&other, other_screen),
            0,
            0,
            0,
        )
        .unwrap();
    other.flush().unwrap();
    thread::sleep(Duration::from_millis(400));
    let reported = inbox.take();
    assert!(
        reported.iter().any(|event| matches!(
            event,
            GuardEvent::Hand {
                from: Whose::Program,
                what: Hand::Key,
                ..
            }
        )),
        "another program's key is a program's: {reported:?}"
    );

    // Tab while a question waits: grabbed, so the window never gets it,
    // and a program's Tab does not count as the user's answer.
    let now = system.now();
    assert!(system.watch_tab(Some((now, now + Duration::from_secs(5)))));
    heard.clear();
    while let Ok(Some(_)) = conn.poll_for_event() {}
    other
        .xtest_fake_input(
            x11rb::protocol::xproto::KEY_PRESS_EVENT,
            23, // Tab on the usual layout
            x11rb::CURRENT_TIME,
            screen::root(&other, other_screen),
            0,
            0,
            0,
        )
        .unwrap();
    other.flush().unwrap();
    thread::sleep(Duration::from_millis(200));
    other
        .xtest_fake_input(
            x11rb::protocol::xproto::KEY_RELEASE_EVENT,
            23,
            x11rb::CURRENT_TIME,
            screen::root(&other, other_screen),
            0,
            0,
            0,
        )
        .unwrap();
    other.flush().unwrap();
    thread::sleep(Duration::from_millis(400));
    let mut tab_reached = false;
    while let Ok(Some(event)) = conn.poll_for_event() {
        if matches!(event, Event::KeyPress(k) if k.detail == 23) {
            tab_reached = true;
        }
    }
    assert!(!tab_reached, "the grabbed Tab never reached the window");
    let reported = inbox.take();
    assert!(
        !reported.iter().any(|event| matches!(
            event,
            GuardEvent::Hand {
                what: Hand::Tab,
                ..
            }
        )),
        "a program's Tab is no answer: {reported:?}"
    );
    assert!(system.watch_tab(None));

    // Hands down is asked without naming anything.
    system.send(Input::KeyDown(Key::Shift)).unwrap();
    thread::sleep(Duration::from_millis(150));
    assert!(system.hands_down());
    system.send(Input::KeyUp(Key::Shift)).unwrap();
    thread::sleep(Duration::from_millis(150));
    assert!(!system.hands_down());

    // Typing into a real app: Bangla and an emoji land as text.
    let _ = std::fs::remove_file("/tmp/mikuda-typed.txt");
    let app = format!("{}/../probe/type_app.py", env!("CARGO_MANIFEST_DIR"));
    let mut child = std::process::Command::new("python3")
        .arg(&app)
        .spawn()
        .expect("the GTK typing app starts");
    thread::sleep(Duration::from_millis(1500));
    let windows = system.windows();
    let typing = windows
        .iter()
        .find(|open| open.title == "Mikuda Type Probe")
        .expect("the typing app is listed");
    assert!(system.window(WindowAction::Show, &typing.id));
    thread::sleep(Duration::from_millis(600));
    for letter in "বাংলা a😀".chars() {
        system.send(Input::Text(letter)).unwrap();
        thread::sleep(Duration::from_millis(60));
    }
    thread::sleep(Duration::from_millis(600));
    let typed = std::fs::read_to_string("/tmp/mikuda-typed.txt").unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(typed, "বাংলা a😀");
}

#[test]
#[ignore = "needs an X11 desktop with a window manager"]
fn linux_desktop_stage_and_keyboard() {
    use crate::{
        guard::Inbox,
        input::{Input, Key},
        screen::Picture,
        system::{Piece, Typed},
    };
    assert_eq!(session::session(), session::Session::X11);
    let system = Linux;
    let inbox = Inbox::default();
    system.watch(inbox).unwrap();

    // A window underneath, to see where clicks land.
    let (conn, screen_num) = session::connect().unwrap();
    let root = screen::root(&conn, screen_num);
    let under = conn.generate_id().unwrap();
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        under,
        root,
        100,
        100,
        400,
        300,
        0,
        WindowClass::INPUT_OUTPUT,
        COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .background_pixel(0x00ff00)
            .event_mask(EventMask::BUTTON_PRESS | EventMask::EXPOSURE),
    )
    .unwrap();
    conn.map_window(under).unwrap();
    conn.flush().unwrap();
    thread::sleep(Duration::from_millis(500));
    let placed = screen::area(&conn, screen_num, under).unwrap();
    let (cx, cy) = (placed.x + 100, placed.y + 80);

    let mut stage = system.stage(true).unwrap();
    let red = Picture {
        width: 120,
        height: 80,
        pixels: [255, 0, 0, 255].repeat(120 * 80),
        covered: Vec::new(),
    };

    // The character shows, and Mikuda's own picture paints over it.
    assert!(stage.show(Piece::Character, (cx - 60, cy - 40), &red));
    thread::sleep(Duration::from_millis(300));
    let monitors = system.monitors().unwrap();
    let picture = system.capture(&monitors[0]).unwrap();
    let (px, py) = (cx - monitors[0].area.x, cy - monitors[0].area.y);
    assert!(
        picture.is_covered(px, py),
        "Mikuda does not see its own character"
    );

    // A click on the character is a touch, from a program here.
    system.touches();
    let (other, other_screen) = session::connect().unwrap();
    use x11rb::protocol::xtest::ConnectionExt as _;
    let click = |other: &x11rb::rust_connection::RustConnection| {
        other
            .xtest_fake_input(
                x11rb::protocol::xproto::MOTION_NOTIFY_EVENT,
                0,
                x11rb::CURRENT_TIME,
                screen::root(other, other_screen),
                cx as i16,
                cy as i16,
                0,
            )
            .unwrap();
        other
            .xtest_fake_input(
                x11rb::protocol::xproto::BUTTON_PRESS_EVENT,
                1,
                x11rb::CURRENT_TIME,
                screen::root(other, other_screen),
                0,
                0,
                0,
            )
            .unwrap();
        other
            .xtest_fake_input(
                x11rb::protocol::xproto::BUTTON_RELEASE_EVENT,
                1,
                x11rb::CURRENT_TIME,
                screen::root(other, other_screen),
                0,
                0,
                0,
            )
            .unwrap();
        other.flush().unwrap();
    };
    click(&other);
    thread::sleep(Duration::from_millis(400));
    let touches = system.touches();
    assert!(
        touches.iter().any(|touch| touch.down),
        "the click on Mikuda was a touch: {touches:?}"
    );
    // And it did not fall through to the window underneath.
    let mut under_clicks = 0;
    while let Ok(Some(event)) = conn.poll_for_event() {
        if matches!(event, Event::ButtonPress(_)) {
            under_clicks += 1;
        }
    }
    assert_eq!(under_clicks, 0, "the character keeps its clicks");

    // The drawing lets clicks through to underneath.
    stage.hide(Piece::Character);
    assert!(stage.show(Piece::Drawing, (cx - 60, cy - 40), &red));
    thread::sleep(Duration::from_millis(200));
    click(&other);
    thread::sleep(Duration::from_millis(400));
    let mut under_clicks = 0;
    while let Ok(Some(event)) = conn.poll_for_event() {
        if matches!(event, Event::ButtonPress(_)) {
            under_clicks += 1;
        }
    }
    assert_eq!(under_clicks, 1, "the drawing lets the click through");
    stage.hide(Piece::Drawing);

    // The text box takes the keyboard, and typed words arrive.
    assert!(stage.show(Piece::Character, (cx - 60, cy - 40), &red));
    assert!(stage.take_keyboard());
    system.send(Input::Text('x')).unwrap();
    system.send(Input::KeyDown(Key::Backspace)).unwrap();
    system.send(Input::KeyUp(Key::Backspace)).unwrap();
    system.send(Input::KeyDown(Key::Enter)).unwrap();
    system.send(Input::KeyUp(Key::Enter)).unwrap();
    thread::sleep(Duration::from_millis(400));
    let typed = stage.pump();
    assert!(
        typed.contains(&Typed::Text("x".into())),
        "the letter arrived: {typed:?}"
    );
    assert!(typed.contains(&Typed::Backspace), "{typed:?}");
    assert!(
        typed.contains(&Typed::Enter { real: false }),
        "Mikuda's own Enter is not the user's: {typed:?}"
    );
    stage.give_keyboard_back();
    stage.hide(Piece::Character);
}

#[test]
#[ignore = "needs an X11 desktop, a window manager and the AT-SPI bus"]
fn linux_desktop_things_and_names() {
    assert_eq!(session::session(), session::Session::X11);
    let system = Linux;
    let app = format!("{}/../probe/gtk_app.py", env!("CARGO_MANIFEST_DIR"));
    let mut child = std::process::Command::new("python3")
        .arg(&app)
        .spawn()
        .expect("the GTK app starts");
    // The app needs a moment to reach the accessibility bus.
    let mut things = Vec::new();
    for _ in 0..40 {
        thread::sleep(Duration::from_millis(500));
        if let Some(front) = system.front()
            && front.title == "Mikuda AT-SPI Probe"
            && let Some(found) = system.things(&front)
            && found.iter().any(|thing| thing.name == "Save Document")
        {
            things = found;
            break;
        }
    }
    let button = things
        .iter()
        .find(|thing| thing.name == "Save Document")
        .expect("the button is in the list");
    assert_eq!(button.kind, "button");
    assert!(button.area.width > 0 && button.area.height > 0);
    assert!(
        things.iter().any(|thing| thing.kind == "field"),
        "the entry is a field: {things:?}"
    );

    // The name at the button's middle is the button's.
    let (cx, cy) = (
        button.area.x + button.area.width / 2,
        button.area.y + button.area.height / 2,
    );
    let mut named = None;
    for _ in 0..20 {
        named = system.name_at(cx, cy);
        if named.as_deref() == Some("Save Document") {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    assert_eq!(named.as_deref(), Some("Save Document"));
    let area = system.area_at(cx, cy).expect("a box at the button");
    assert!(area.contains(cx, cy));

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
#[ignore = "needs an X11 desktop and the downloaded voice archives"]
fn linux_desktop_voice_files_and_talk_key() {
    use crate::input::{Input, Key};
    assert_eq!(session::session(), session::Session::X11);
    let system = Linux;
    let probe = format!("{}/../probe/voice", env!("CARGO_MANIFEST_DIR"));
    let into = std::env::temp_dir().join("mikuda-voice-test");
    let _ = std::fs::remove_dir_all(&into);
    std::fs::create_dir_all(&into).unwrap();

    // The real Whisper archive unpacks, and its program runs.
    system
        .unpack(
            &std::path::Path::new(&probe).join("whisper.tar.gz"),
            &[
                "whisper-bin-ubuntu-x64/whisper-server".to_string(),
                "whisper-bin-ubuntu-x64/libwhisper.so.1".to_string(),
            ],
            &into,
        )
        .unwrap();
    let server = into.join("whisper-bin-ubuntu-x64/whisper-server");
    assert!(server.is_file());
    let ran = std::process::Command::new(&server)
        .arg("--help")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&ran.stdout).contains("whisper")
            || String::from_utf8_lossy(&ran.stderr).contains("whisper"),
        "whisper-server runs"
    );

    // The sherpa library loads in the voice process: with dummy model
    // files it must fail on the model, not on the library.
    system
        .unpack(
            &std::path::Path::new(&probe).join("sherpa.tar.bz2"),
            &[
                "sherpa-onnx-v2.0.4-linux-x64-shared-lib/lib/libonnxruntime.so".to_string(),
                "sherpa-onnx-v2.0.4-linux-x64-shared-lib/lib/libsherpa-onnx-c-api.so".to_string(),
            ],
            &into,
        )
        .unwrap();
    let voice = into.join("voice");
    std::fs::create_dir_all(&voice).unwrap();
    for file in ["libonnxruntime.so", "libsherpa-onnx-c-api.so"] {
        std::fs::copy(
            into.join("sherpa-onnx-v2.0.4-linux-x64-shared-lib/lib")
                .join(file),
            voice.join(file),
        )
        .unwrap();
    }
    for file in [
        "model.onnx",
        "voices.bin",
        "tokens.txt",
        "lexicon-us-en.txt",
    ] {
        std::fs::write(voice.join(file), b"not a model").unwrap();
    }
    let mikuda = format!("{}/target/debug/mikuda", env!("CARGO_MANIFEST_DIR"));
    let out = std::process::Command::new(mikuda)
        .arg("voice-process")
        .arg(&voice)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !said.contains("Cannot load"),
        "the sherpa library itself loaded: {said}"
    );

    // The talk key is grabbed, and holding it is heard.
    let (send, heard) = std::sync::mpsc::channel();
    let key = crate::voice::settings::TalkKey::read("ctrl+space").unwrap();
    system.talk_key(key, send).unwrap();
    system.send(Input::KeyDown(Key::Ctrl)).unwrap();
    system.send(Input::KeyDown(Key::Char(' '))).unwrap();
    thread::sleep(Duration::from_millis(300));
    system.send(Input::KeyUp(Key::Char(' '))).unwrap();
    system.send(Input::KeyUp(Key::Ctrl)).unwrap();
    let mut states = Vec::new();
    while let Ok(state) = heard.recv_timeout(Duration::from_secs(2)) {
        states.push(state);
        if states.len() == 2 {
            break;
        }
    }
    assert_eq!(states, vec![true, false], "down then up");
    let _ = std::fs::remove_dir_all(&into);
}

#[test]
#[ignore = "needs a session bus with a keyring"]
fn linux_desktop_secrets_files_and_autostart() {
    use crate::system::Place;
    let system = Linux;

    // A key kept in the keyring comes back, and goes when removed.
    system
        .keep_secret("mikuda-test-key", Some("not-a-real-key"))
        .unwrap();
    assert_eq!(
        system.secret("mikuda-test-key").as_deref(),
        Some("not-a-real-key")
    );
    system.keep_secret("mikuda-test-key", None).unwrap();
    assert_eq!(system.secret("mikuda-test-key"), None);

    // Sealed words are hidden and come back.
    let sealed = system.seal(b"numbers of a voice").unwrap();
    assert!(!sealed.windows(7).any(|part| part == b"numbers"));
    assert_eq!(system.unseal(&sealed).unwrap(), b"numbers of a voice");

    // Trash and back, with a Bangla name.
    let folder = std::env::temp_dir().join("mikuda-files-test");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("বাংলা note.txt");
    std::fs::write(&file, b"hello").unwrap();
    let files = system.files().unwrap();
    files.recycle(std::slice::from_ref(&file)).unwrap();
    assert!(!file.exists());
    files.restore(&file).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"hello");

    // Zip and unzip, never replacing.
    let archive = folder.join("notes.zip");
    files
        .zip(std::slice::from_ref(&file), &archive, &|| false)
        .unwrap();
    let out = folder.join("out");
    files.unzip(&archive, &out, &|| false).unwrap();
    let found = std::fs::read_dir(&out)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .count();
    assert!(found >= 1, "something came out of the archive");

    // Places and autostart.
    assert!(files.place(Place::Desktop).is_ok() || files.place(Place::Downloads).is_ok());
    system.start_with_system(true).unwrap();
    assert_eq!(system.starts_with_system(), Some(true));
    system.start_with_system(false).unwrap();
    assert_eq!(system.starts_with_system(), Some(false));

    // One Mikuda at a time.
    let asked = system.only_one(false);
    if let Some(asked) = asked {
        assert!(!asked());
        assert!(system.only_one(false).is_none());
    }
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn browser_helper_is_told_to_browsers_that_are_here() {
    let config = std::env::temp_dir().join("mikuda-browser-test");
    let _ = std::fs::remove_dir_all(&config);
    // Chromium is "here"; Chrome is not.
    std::fs::create_dir_all(config.join("chromium")).unwrap();
    let helper = config.join("chrome-helper.json");
    std::fs::write(&helper, b"{\"name\":\"com.mikuda.background\"}").unwrap();
    // SAFETY: this test runs alone in its own process for this variable.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", &config) };
    let system = Linux;
    system
        .add_browser_helper("com.mikuda.background", &helper)
        .unwrap();
    let told = config.join("chromium/NativeMessagingHosts/com.mikuda.background.json");
    assert_eq!(
        std::fs::read_to_string(&told).unwrap(),
        "{\"name\":\"com.mikuda.background\"}"
    );
    assert!(
        !config.join("google-chrome").exists(),
        "no folder made for a browser that is not here"
    );
    // Telling again is fine.
    system
        .add_browser_helper("com.mikuda.background", &helper)
        .unwrap();
    unsafe { std::env::remove_var("XDG_CONFIG_HOME") };
    let _ = std::fs::remove_dir_all(&config);
}
