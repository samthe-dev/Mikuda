//! Mikuda's windows: see-through, above everything, and they never take
//! the keyboard except for the text box.
//!
//! Each piece is its own override-redirect window, so the window manager
//! leaves it alone: no frame, no taskbar entry, no focus stealing. With
//! a compositor (Cinnamon has one) the empty parts are truly see-through;
//! without one they are black, which is why the live test matters. Clicks
//! pass through the pieces that only show something, by an empty input
//! shape. Mikuda's own pictures paint over these windows (see `covers`),
//! since X11 cannot leave them out of a screenshot.

use std::{
    thread,
    time::{Duration, Instant},
};

use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        shape::{ConnectionExt as _, SK, SO},
        xfixes::ConnectionExt as _,
        xproto::{
            AtomEnum, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _, CreateGCAux,
            CreateWindowAux, EventMask, Gcontext, ImageFormat, InputFocus, PropMode, StackMode,
            VisualClass, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

use super::{screen, session, watch};
use crate::{
    screen::Picture,
    system::{Piece, Stage, Typed, covers},
};

/// Lowest first.
const PIECES: [Piece; 6] = [
    Piece::Drawing,
    Piece::Outline,
    Piece::Bar,
    Piece::Character,
    Piece::Cursor,
    Piece::Pill,
];
const LONGEST_PASTE: usize = 8000;

struct Pane {
    window: Window,
    visible: bool,
    through: bool,
}

pub struct LinuxStage {
    conn: RustConnection,
    screen: usize,
    depth: u8,
    gc: Gcontext,
    panes: [Pane; 6],
    /// Paint over these windows in Mikuda's own pictures.
    cover: bool,
    /// The window that had the keyboard before the text box.
    before: Option<Window>,
    had_keyboard: bool,
}

/// The 32-bit visual a see-through window needs, if this desktop has one.
fn argb_visual(conn: &RustConnection, screen: usize) -> Option<(u32, u8)> {
    let root = &conn.setup().roots[screen];
    root.allowed_depths
        .iter()
        .filter(|depth| depth.depth == 32)
        .flat_map(|depth| &depth.visuals)
        .find(|visual| visual.class == VisualClass::TRUE_COLOR)
        .map(|visual| (visual.visual_id, 32))
        .or(Some((root.root_visual, root.root_depth)))
}

pub fn make(hidden: bool) -> Result<Box<dyn Stage>, String> {
    let (conn, screen) = session::connect()?;
    let (visual, depth) =
        argb_visual(&conn, screen).ok_or("This desktop has no window Mikuda can draw in.")?;
    let root = screen::root(&conn, screen);
    let colormap = conn
        .generate_id()
        .map_err(|_| "I could not make my window.".to_string())?;
    conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)
        .map_err(|_| "I could not make my window.".to_string())?;
    let gc = conn
        .generate_id()
        .map_err(|_| "I could not make my window.".to_string())?;
    conn.create_gc(gc, root, &CreateGCAux::new())
        .map_err(|_| "I could not make my window.".to_string())?;

    let mut panes = Vec::new();
    for piece in PIECES {
        let window = conn
            .generate_id()
            .map_err(|_| "I could not make my window.".to_string())?;
        let through = matches!(piece, Piece::Cursor | Piece::Outline | Piece::Drawing);
        conn.create_window(
            depth,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .background_pixel(0)
                .border_pixel(0)
                .colormap(colormap)
                .override_redirect(1)
                .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::FOCUS_CHANGE),
        )
        .map_err(|_| "I could not make my window.".to_string())?;
        // Named, so the user and the window list can tell whose it is.
        conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"Mikuda",
        )
        .ok();
        conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"mikuda\0Mikuda\0",
        )
        .ok();
        if let Some(pid) = screen::atom(&conn, "_NET_WM_PID") {
            conn.change_property32(
                PropMode::REPLACE,
                window,
                pid,
                AtomEnum::CARDINAL,
                &[std::process::id()],
            )
            .ok();
        }
        panes.push(Pane {
            window,
            visible: false,
            through,
        });
    }
    let panes: [Pane; 6] = panes
        .try_into()
        .map_err(|_| "I could not make my window.")?;
    let mut stage = LinuxStage {
        conn,
        screen,
        depth,
        gc,
        panes,
        cover: hidden,
        before: None,
        had_keyboard: false,
    };
    for piece in PIECES {
        let through = stage.pane(piece).through;
        stage.pass_through(piece, through);
    }
    stage.conn.flush().ok();
    Ok(Box::new(stage))
}

impl LinuxStage {
    fn pane(&mut self, piece: Piece) -> &mut Pane {
        let at = PIECES.iter().position(|p| *p == piece).unwrap_or(0);
        &mut self.panes[at]
    }

    /// Each visible one above the one before, in piece order.
    fn stack(&self) {
        for pane in self.panes.iter().filter(|pane| pane.visible) {
            let _ = self.conn.configure_window(
                pane.window,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            );
        }
        let _ = self.conn.flush();
    }

    /// Read the clipboard, for Ctrl+V in the text box.
    fn paste(&self) -> Option<String> {
        let clipboard = screen::atom(&self.conn, "CLIPBOARD")?;
        let utf8 = screen::atom(&self.conn, "UTF8_STRING")?;
        let wanted = screen::atom(&self.conn, "MIKUDA_PASTE")?;
        let window = self.panes[3].window;
        self.conn
            .convert_selection(window, clipboard, utf8, wanted, x11rb::CURRENT_TIME)
            .ok()?;
        self.conn.flush().ok()?;
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            match self.conn.poll_for_event() {
                Ok(Some(Event::SelectionNotify(notice)))
                    if notice.property != u32::from(AtomEnum::NONE) =>
                {
                    let bytes = screen::property(&self.conn, window, "MIKUDA_PASTE", utf8)?;
                    let text = String::from_utf8_lossy(&bytes).into_owned();
                    return Some(text.chars().take(LONGEST_PASTE).collect());
                }
                Ok(_) => thread::sleep(Duration::from_millis(5)),
                Err(_) => return None,
            }
        }
        None
    }
}

impl Stage for LinuxStage {
    fn show(&mut self, piece: Piece, at: (i32, i32), picture: &Picture) -> bool {
        if picture.width <= 0 || picture.height <= 0 {
            return false;
        }
        let window = self.pane(piece).window;
        let was = self.pane(piece).visible;
        let placed = self
            .conn
            .configure_window(
                window,
                &ConfigureWindowAux::new()
                    .x(at.0)
                    .y(at.1)
                    .width(picture.width as u32)
                    .height(picture.height as u32),
            )
            .is_ok();
        if !placed {
            return false;
        }
        if !was {
            let _ = self.conn.map_window(window);
            self.pane(piece).visible = true;
        }
        // The picture is red-first and already mixed with its see-through
        // parts; the window wants blue-first.
        let mut pixels = Vec::with_capacity(picture.pixels.len());
        for pixel in picture.pixels.as_chunks::<4>().0 {
            pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        let drawn = self
            .conn
            .put_image(
                ImageFormat::Z_PIXMAP,
                window,
                self.gc,
                picture.width as u16,
                picture.height as u16,
                0,
                0,
                0,
                self.depth,
                &pixels,
            )
            .is_ok()
            && self.conn.flush().is_ok();
        if drawn && self.cover {
            covers::show(piece, at, picture);
        }
        if drawn {
            // The input shape is set again now the window has its size:
            // set before mapping, some servers forget it.
            let through = self.pane(piece).through;
            self.pass_through(piece, through);
            self.stack();
        }
        drawn
    }

    fn hide(&mut self, piece: Piece) {
        covers::hide(piece);
        let (window, visible) = {
            let pane = self.pane(piece);
            (pane.window, pane.visible)
        };
        if visible {
            let _ = self.conn.unmap_window(window);
            let _ = self.conn.flush();
            self.pane(piece).visible = false;
        }
    }

    fn pass_through(&mut self, piece: Piece, on: bool) {
        let window = self.pane(piece).window;
        self.pane(piece).through = on;
        if on {
            // An empty input shape: clicks land underneath.
            let _ = self.conn.shape_rectangles(
                SO::SET,
                SK::INPUT,
                x11rb::protocol::xproto::ClipOrdering::UNSORTED,
                window,
                0,
                0,
                &[],
            );
        } else {
            let _ = self
                .conn
                .xfixes_set_window_shape_region(window, SK::INPUT, 0, 0, x11rb::NONE);
        }
        let _ = self.conn.flush();
    }

    fn pump(&mut self) -> Vec<Typed> {
        let mut typed = Vec::new();
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            match event {
                Event::KeyPress(key) => {
                    if let Some(what) = self.typed(key.detail, key.state) {
                        typed.push(what);
                    }
                }
                Event::FocusOut(_) if self.had_keyboard => {
                    // Only say it once, and only if focus really left us.
                    let focus = self
                        .conn
                        .get_input_focus()
                        .ok()
                        .and_then(|cookie| cookie.reply().ok())
                        .map(|reply| reply.focus);
                    if focus != Some(self.panes[3].window) {
                        self.had_keyboard = false;
                        typed.push(Typed::Left);
                    }
                }
                Event::FocusIn(_) => {
                    self.had_keyboard = true;
                }
                _ => {}
            }
        }
        typed
    }

    fn take_keyboard(&mut self) -> bool {
        // The character is always there; the bar may not be yet.
        let window = self.panes[3].window;
        if let Some(active) = screen::active(&self.conn, self.screen)
            && active != window
        {
            self.before = Some(active);
        }
        let asked = self
            .conn
            .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
            .is_ok()
            && self.conn.flush().is_ok();
        thread::sleep(Duration::from_millis(30));
        let ours = asked
            && self
                .conn
                .get_input_focus()
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|reply| reply.focus == window);
        self.had_keyboard = ours;
        // Anything typed before now was not meant for the box.
        while let Ok(Some(_)) = self.conn.poll_for_event() {}
        ours
    }

    fn give_keyboard_back(&mut self) {
        let window = self.panes[3].window;
        let focus = self
            .conn
            .get_input_focus()
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.focus);
        // Only if the user has not switched apps.
        if focus == Some(window) {
            match self.before {
                Some(before) if before != 0 => {
                    let _ =
                        self.conn
                            .set_input_focus(InputFocus::PARENT, before, x11rb::CURRENT_TIME);
                }
                _ => {
                    let _ = self.conn.set_input_focus(
                        InputFocus::POINTER_ROOT,
                        x11rb::NONE,
                        x11rb::CURRENT_TIME,
                    );
                }
            }
            let _ = self.conn.flush();
        }
        self.had_keyboard = false;
    }
}

impl LinuxStage {
    /// What one key press in the text box means.
    fn typed(&self, keycode: u8, state: x11rb::protocol::xproto::KeyButMask) -> Option<Typed> {
        use x11rb::protocol::xproto::KeyButMask;
        let keysym = super::input::keysym_at(&self.conn, keycode, state)?;
        match keysym {
            0xff08 | 0xffff => Some(Typed::Backspace),
            0xff0d | 0xff8d => Some(Typed::Enter {
                // A program's Enter must not send the user's words.
                real: !watch::was_synthetic(u32::from(keycode)),
            }),
            0xff1b => Some(Typed::Escape),
            // Ctrl+V pastes.
            0x76 if state.contains(KeyButMask::CONTROL) => self.paste().map(Typed::Text),
            _ if state.contains(KeyButMask::CONTROL) || state.contains(KeyButMask::MOD1) => None,
            _ => letter_of(keysym).map(|letter| Typed::Text(letter.to_string())),
        }
    }
}

/// The character a keysym stands for, if it stands for one.
fn letter_of(keysym: u32) -> Option<char> {
    let code = if keysym >= 0x0100_0000 {
        keysym - 0x0100_0000
    } else if (0x20..0x100).contains(&keysym) {
        keysym
    } else {
        return None;
    };
    char::from_u32(code).filter(|letter| !letter.is_control())
}

impl Drop for LinuxStage {
    fn drop(&mut self) {
        for piece in PIECES {
            covers::hide(piece);
        }
        for pane in &self.panes {
            let _ = self.conn.destroy_window(pane.window);
        }
        let _ = self.conn.flush();
    }
}
