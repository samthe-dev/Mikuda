//! Copying text. On X11 the clipboard is not a box things are put in:
//! the program that copied keeps the text and hands it over when another
//! program pastes. So one quiet thread owns it and answers, until the
//! user copies something else somewhere else.

use std::{
    sync::{
        Mutex, OnceLock,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};

use x11rb::{
    COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
            SelectionNotifyEvent, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{screen, session};

struct Asked {
    text: String,
    done: Sender<Result<(), String>>,
}

fn keeper() -> &'static Mutex<Option<Sender<Asked>>> {
    static KEEPER: OnceLock<Mutex<Option<Sender<Asked>>>> = OnceLock::new();
    KEEPER.get_or_init(|| Mutex::new(None))
}

pub fn copy(text: &str) -> Result<(), String> {
    let mut keeper = keeper().lock().unwrap_or_else(|e| e.into_inner());
    if keeper.is_none() {
        let (send, receive) = mpsc::channel::<Asked>();
        thread::spawn(move || keep(receive));
        *keeper = Some(send);
    }
    let (done, answer) = mpsc::channel();
    keeper
        .as_ref()
        .unwrap()
        .send(Asked {
            text: text.to_string(),
            done,
        })
        .map_err(|_| "The clipboard could not be reached.".to_string())?;
    answer
        .recv_timeout(Duration::from_secs(3))
        .map_err(|_| "The clipboard did not answer.".to_string())?
}

struct Atoms {
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
    string: Atom,
    text: Atom,
}

fn atoms(conn: &RustConnection) -> Option<Atoms> {
    Some(Atoms {
        clipboard: screen::atom(conn, "CLIPBOARD")?,
        targets: screen::atom(conn, "TARGETS")?,
        utf8: screen::atom(conn, "UTF8_STRING")?,
        string: u32::from(AtomEnum::STRING),
        text: screen::atom(conn, "TEXT")?,
    })
}

fn keep(receive: Receiver<Asked>) {
    let Ok((conn, screen)) = session::connect() else {
        // Every copy from now on gets the same honest answer.
        while let Ok(asked) = receive.recv() {
            let _ = asked.done.send(Err(session::session().trouble().into()));
        }
        return;
    };
    let Some(atoms) = atoms(&conn) else { return };
    let Ok(window) = conn.generate_id() else {
        return;
    };
    let made = conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        window,
        screen::root(&conn, screen),
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        COPY_FROM_PARENT,
        &CreateWindowAux::new(),
    );
    if made.is_err() {
        return;
    }
    let mut held = String::new();
    loop {
        // A new copy to hold?
        while let Ok(asked) = receive.try_recv() {
            held = asked.text;
            let owned = conn
                .set_selection_owner(window, atoms.clipboard, x11rb::CURRENT_TIME)
                .is_ok()
                && conn.flush().is_ok()
                && conn
                    .get_selection_owner(atoms.clipboard)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|reply| reply.owner == window);
            let _ = asked.done.send(if owned {
                Ok(())
            } else {
                Err("Another program holds the clipboard just now.".into())
            });
        }
        // A paste asking for what we hold?
        match conn.poll_for_event() {
            Ok(Some(Event::SelectionRequest(request))) => {
                answer(&conn, &atoms, &held, &request);
            }
            Ok(Some(Event::SelectionClear(_))) => {
                // The user copied something else. Ours is no longer wanted.
                held.clear();
            }
            Ok(_) => thread::sleep(Duration::from_millis(15)),
            Err(_) => return,
        }
    }
}

fn answer(
    conn: &RustConnection,
    atoms: &Atoms,
    held: &str,
    request: &x11rb::protocol::xproto::SelectionRequestEvent,
) {
    // Old programs name no property; the target itself is used then.
    let property = if request.property == u32::from(AtomEnum::NONE) {
        request.target
    } else {
        request.property
    };
    let given = if request.target == atoms.targets {
        conn.change_property32(
            PropMode::REPLACE,
            request.requestor,
            property,
            AtomEnum::ATOM,
            &[atoms.targets, atoms.utf8, atoms.string, atoms.text],
        )
        .is_ok()
    } else if request.target == atoms.utf8 || request.target == atoms.text {
        conn.change_property8(
            PropMode::REPLACE,
            request.requestor,
            property,
            request.target,
            held.as_bytes(),
        )
        .is_ok()
    } else if request.target == atoms.string {
        // The old plain kind cannot hold Bangla; what fits, goes.
        let plain: Vec<u8> = held
            .chars()
            .map(|ch| if ch.is_ascii() { ch as u8 } else { b'?' })
            .collect();
        conn.change_property8(
            PropMode::REPLACE,
            request.requestor,
            property,
            request.target,
            &plain,
        )
        .is_ok()
    } else {
        false
    };
    let event = SelectionNotifyEvent {
        response_type: x11rb::protocol::xproto::SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: request.time,
        requestor: request.requestor,
        selection: request.selection,
        target: request.target,
        property: if given {
            property
        } else {
            u32::from(AtomEnum::NONE)
        },
    };
    let _ = conn.send_event(false, request.requestor, EventMask::default(), event);
    let _ = conn.flush();
}
