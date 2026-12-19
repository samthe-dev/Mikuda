//! The open windows, and asking the window manager to show, shrink,
//! grow or close one. The window manager keeps the list (EWMH); Mikuda
//! only asks, the app may still say no to closing.

use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageData, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
};

use super::{screen, session};
use crate::system::{OpenWindow, WindowAction};

fn listed(conn: &x11rb::rust_connection::RustConnection, screen: usize) -> Vec<Window> {
    let Some(bytes) = screen::property(
        conn,
        screen::root(conn, screen),
        "_NET_CLIENT_LIST",
        u32::from(AtomEnum::WINDOW),
    ) else {
        return Vec::new();
    };
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|four| u32::from_ne_bytes(*four))
        .filter(|id| *id != 0)
        .collect()
}

fn minimized(conn: &x11rb::rust_connection::RustConnection, window: Window) -> bool {
    // WM_STATE: 0 withdrawn, 1 normal, 3 iconic (minimized).
    screen::property(conn, window, "WM_STATE", u32::from(AtomEnum::ANY))
        .and_then(|bytes| {
            bytes
                .get(..4)
                .map(|four| u32::from_ne_bytes(four.try_into().unwrap()))
        })
        .is_some_and(|state| state == 3)
}

pub fn windows() -> Vec<OpenWindow> {
    let Ok((conn, screen)) = session::connect() else {
        return Vec::new();
    };
    let front = screen::active(&conn, screen);
    listed(&conn, screen)
        .into_iter()
        .map(|window| OpenWindow {
            id: window.to_string(),
            title: screen::title(&conn, window),
            app: screen::app_name(&conn, window),
            minimized: minimized(&conn, window),
            front: front == Some(window),
        })
        .collect()
}

/// A message to the window manager about one window.
fn ask(
    conn: &x11rb::rust_connection::RustConnection,
    screen: usize,
    window: Window,
    name: &str,
    data: [u32; 5],
) -> bool {
    let Some(kind) = screen::atom(conn, name) else {
        return false;
    };
    let event = ClientMessageEvent::new(32, window, kind, ClientMessageData::from(data));
    conn.send_event(
        false,
        screen::root(conn, screen),
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
    .is_ok()
        && conn.flush().is_ok()
}

pub fn window(action: WindowAction, id: &str) -> bool {
    let Ok(window) = id.parse::<Window>() else {
        return false;
    };
    let Ok((conn, screen)) = session::connect() else {
        return false;
    };
    match action {
        // Show: bring it to the front, un-minimizing on the way.
        WindowAction::Show => ask(&conn, screen, window, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]),
        WindowAction::Minimize => {
            // WM_CHANGE_STATE with IconicState, the old way every window
            // manager still honours.
            ask(&conn, screen, window, "WM_CHANGE_STATE", [3, 0, 0, 0, 0])
        }
        WindowAction::Maximize => {
            let (Some(vertical), Some(horizontal)) = (
                screen::atom(&conn, "_NET_WM_STATE_MAXIMIZED_VERT"),
                screen::atom(&conn, "_NET_WM_STATE_MAXIMIZED_HORZ"),
            ) else {
                return false;
            };
            // 1 is "add", 1 again is "a normal program asks".
            ask(
                &conn,
                screen,
                window,
                "_NET_WM_STATE",
                [1, vertical, horizontal, 1, 0],
            )
        }
        // Only asks the app, which may ask about unsaved work.
        WindowAction::Close => ask(&conn, screen, window, "_NET_CLOSE_WINDOW", [0, 1, 0, 0, 0]),
    }
}
