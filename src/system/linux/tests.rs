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
    assert!(system.window(WindowAction::Close, &ours.id));
    for _ in 0..50 {
        if let Ok(Some(Event::ClientMessage(message))) = conn.poll_for_event() {
            let delete = screen::atom(&conn, "WM_DELETE_WINDOW").unwrap();
            if message.data.as_data32()[0] == delete {
                conn.destroy_window(window).unwrap();
                conn.flush().unwrap();
                break;
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(Duration::from_millis(600));
    assert!(
        system
            .windows()
            .iter()
            .all(|open| open.title != "Mikuda Linux Probe")
    );
}
