//! Monitors, pictures of them, the front window and the pointer.
//!
//! Everything is in real pixels, as the X11 server counts them. Monitors
//! come from RandR, pictures from reading the root window, and the front
//! window from the window manager's own notes (EWMH), which Cinnamon,
//! MATE and Xfce all keep.

use x11rb::{
    connection::Connection,
    protocol::{
        randr::{self, ConnectionExt as _},
        xproto::{Atom, AtomEnum, ConnectionExt as _, ImageFormat, Window},
    },
    rust_connection::RustConnection,
};

use super::session;
use crate::{
    screen::{Monitor, Picture, Rect},
    system::Front,
};

pub(super) fn root(conn: &RustConnection, screen: usize) -> Window {
    conn.setup().roots[screen].root
}

pub(super) fn atom(conn: &RustConnection, name: &str) -> Option<Atom> {
    conn.intern_atom(false, name.as_bytes())
        .ok()?
        .reply()
        .ok()
        .map(|reply| reply.atom)
}

/// A window property's raw bytes, or nothing when it is not there.
pub(super) fn property(
    conn: &RustConnection,
    window: Window,
    name: &str,
    kind: Atom,
) -> Option<Vec<u8>> {
    let atom = atom(conn, name)?;
    let reply = conn
        .get_property(false, window, atom, kind, 0, 1024 * 1024)
        .ok()?
        .reply()
        .ok()?;
    if reply.type_ == u32::from(AtomEnum::NONE) {
        return None;
    }
    Some(reply.value)
}

/// A text property: the newer UTF-8 name first, the old plain one after.
pub(super) fn text(conn: &RustConnection, window: Window, utf8: &str, plain: &str) -> String {
    if let Some(bytes) = property(conn, window, utf8, u32::from(AtomEnum::ANY)) {
        let words = String::from_utf8_lossy(&bytes).trim().to_string();
        if !words.is_empty() {
            return words;
        }
    }
    property(conn, window, plain, u32::from(AtomEnum::ANY))
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
        .unwrap_or_default()
}

pub(super) fn title(conn: &RustConnection, window: Window) -> String {
    text(conn, window, "_NET_WM_NAME", "WM_NAME")
}

/// The program's name from WM_CLASS: instance and class, class wins.
/// It is what the user would call the app, in lower case.
pub(super) fn app_name(conn: &RustConnection, window: Window) -> String {
    let Some(bytes) = property(conn, window, "WM_CLASS", u32::from(AtomEnum::ANY)) else {
        return String::new();
    };
    let parts: Vec<String> = bytes
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).to_lowercase())
        .collect();
    parts.last().cloned().unwrap_or_default()
}

/// Where a window is on the whole desktop, decorations and all.
pub(super) fn area(conn: &RustConnection, screen: usize, window: Window) -> Option<Rect> {
    let geometry = conn.get_geometry(window).ok()?.reply().ok()?;
    let place = conn
        .translate_coordinates(window, root(conn, screen), 0, 0)
        .ok()?
        .reply()
        .ok()?;
    // The window manager's frame sits around the window; its thickness is
    // in _NET_FRAME_EXTENTS: left, right, top, bottom.
    let frame = property(
        conn,
        window,
        "_NET_FRAME_EXTENTS",
        u32::from(AtomEnum::CARDINAL),
    )
    .map(|bytes| {
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|four| u32::from_ne_bytes(*four) as i32)
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();
    let (left, right, top, bottom) = match frame.as_slice() {
        [left, right, top, bottom, ..] => (*left, *right, *top, *bottom),
        _ => (0, 0, 0, 0),
    };
    Some(Rect {
        x: i32::from(place.dst_x) - left,
        y: i32::from(place.dst_y) - top,
        width: i32::from(geometry.width) + left + right,
        height: i32::from(geometry.height) + top + bottom,
    })
}

/// The window the window manager calls active, if any.
pub(super) fn active(conn: &RustConnection, screen: usize) -> Option<Window> {
    let bytes = property(
        conn,
        root(conn, screen),
        "_NET_ACTIVE_WINDOW",
        u32::from(AtomEnum::WINDOW),
    )?;
    let id = u32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?);
    (id != 0).then_some(id)
}

pub fn monitors() -> Result<Vec<Monitor>, String> {
    let (conn, screen) = session::connect()?;
    let root = root(&conn, screen);
    let resources = conn
        .randr_get_screen_resources(root)
        .map_err(|_| "The screens could not be asked.".to_string())?
        .reply()
        .map_err(|_| "The screens did not answer.".to_string())?;
    let mut found = Vec::new();
    for output in resources.outputs {
        let Ok(info) = conn
            .randr_get_output_info(output, resources.timestamp)
            .map(|cookie| cookie.reply())
        else {
            continue;
        };
        let Ok(info) = info else { continue };
        if info.connection != randr::Connection::CONNECTED || info.crtc == 0 {
            continue;
        }
        let Ok(crtc) = conn
            .randr_get_crtc_info(info.crtc, resources.timestamp)
            .map(|cookie| cookie.reply())
        else {
            continue;
        };
        let Ok(crtc) = crtc else { continue };
        let name = String::from_utf8_lossy(&info.name).into_owned();
        // Dots per inch from the size the monitor claims, when it claims one.
        let dpi = if info.mm_width > 0 {
            ((f64::from(crtc.width) * 25.4 / f64::from(info.mm_width)).round() as u32)
                .clamp(48, 384)
        } else {
            96
        };
        found.push(Monitor {
            id: name,
            area: Rect {
                x: i32::from(crtc.x),
                y: i32::from(crtc.y),
                width: i32::from(crtc.width),
                height: i32::from(crtc.height),
            },
            dpi,
        });
    }
    if found.is_empty() {
        // No RandR answer worth having: the whole desktop is one screen.
        let setup = &conn.setup().roots[screen];
        found.push(Monitor {
            id: "screen".into(),
            area: Rect {
                x: 0,
                y: 0,
                width: i32::from(setup.width_in_pixels),
                height: i32::from(setup.height_in_pixels),
            },
            dpi: 96,
        });
    }
    // The server can list them in another order without anything changing.
    found.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(found)
}

pub fn capture(monitor: &Monitor) -> Result<Picture, String> {
    let (conn, screen) = session::connect()?;
    let Rect {
        x,
        y,
        width,
        height,
    } = monitor.area;
    let reply = conn
        .get_image(
            ImageFormat::Z_PIXMAP,
            root(&conn, screen),
            x as i16,
            y as i16,
            width as u16,
            height as u16,
            u32::MAX,
        )
        .map_err(|_| "The screen could not be captured.".to_string())?
        .reply()
        .map_err(|_| "The screen could not be captured.".to_string())?;
    let pixels = to_bgra(&conn, screen, reply.depth, width, height, &reply.data)
        .ok_or("The screen came back in a shape Mikuda cannot read.")?;
    let mut picture = Picture {
        width,
        height,
        pixels,
        covered: Vec::new(),
    };
    // X11 cannot leave Mikuda's windows out of the picture, so they are
    // painted over here, as on Windows.
    crate::system::covers::cover(monitor, &mut picture);
    if picture.is_black() {
        return Err("The screen came out black. It may be protected or locked.".into());
    }
    Ok(picture)
}

/// X11 pixels into blue, green, red and one more, row by row, as on Windows.
/// The colour masks come from the screen's own visual, so any layout works.
fn to_bgra(
    conn: &RustConnection,
    screen: usize,
    depth: u8,
    width: i32,
    height: i32,
    data: &[u8],
) -> Option<Vec<u8>> {
    let setup = conn.setup();
    let format = setup
        .pixmap_formats
        .iter()
        .find(|format| format.depth == depth)?;
    let bits = u32::from(format.bits_per_pixel);
    if bits != 24 && bits != 32 {
        return None;
    }
    let pad = u32::from(format.scanline_pad);
    let row_bits = (width as u32 * bits).div_ceil(pad) * pad;
    let stride = (row_bits / 8) as usize;
    let bytes = (bits / 8) as usize;
    let visual = setup.roots[screen]
        .allowed_depths
        .iter()
        .flat_map(|depth| &depth.visuals)
        .find(|visual| visual.visual_id == setup.roots[screen].root_visual)?;
    let part = |pixel: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let most = mask >> shift;
        (((pixel & mask) >> shift) * 255 / most) as u8
    };
    let mut pixels = vec![0_u8; width as usize * height as usize * 4];
    for row in 0..height as usize {
        for column in 0..width as usize {
            let at = row * stride + column * bytes;
            let raw = data.get(at..at + bytes)?;
            let mut pixel = 0_u32;
            for (i, byte) in raw.iter().enumerate() {
                pixel |= u32::from(*byte) << (8 * i);
            }
            let out = (row * width as usize + column) * 4;
            pixels[out] = part(pixel, visual.blue_mask);
            pixels[out + 1] = part(pixel, visual.green_mask);
            pixels[out + 2] = part(pixel, visual.red_mask);
            pixels[out + 3] = 255;
        }
    }
    Some(pixels)
}

/// Without the panel: the window manager's work area, cut to this monitor.
pub fn free_area(monitor: &Monitor) -> Rect {
    let Ok((conn, screen)) = session::connect() else {
        return monitor.area;
    };
    let Some(bytes) = property(
        &conn,
        root(&conn, screen),
        "_NET_WORKAREA",
        u32::from(AtomEnum::CARDINAL),
    ) else {
        return monitor.area;
    };
    let numbers: Vec<i32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|four| u32::from_ne_bytes(*four) as i32)
        .collect();
    // One work area for each desktop; they are all the same shape here.
    let Some([x, y, width, height]) = numbers.get(..4) else {
        return monitor.area;
    };
    let work = Rect {
        x: *x,
        y: *y,
        width: *width,
        height: *height,
    };
    let left = work.x.max(monitor.area.x);
    let top = work.y.max(monitor.area.y);
    let right = (work.x + work.width).min(monitor.area.x + monitor.area.width);
    let bottom = (work.y + work.height).min(monitor.area.y + monitor.area.height);
    if right <= left || bottom <= top {
        return monitor.area;
    }
    Rect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

pub fn front() -> Option<Front> {
    let (conn, screen) = session::connect().ok()?;
    let window = active(&conn, screen)?;
    Some(Front {
        id: window.to_string(),
        app: app_name(&conn, window),
        title: title(&conn, window),
        area: area(&conn, screen, window)?,
        // A window run as root is still ours to see; nothing here is
        // elevated the way Windows means it.
        elevated: false,
    })
}

pub fn pointer() -> (i32, i32) {
    let Ok((conn, screen)) = session::connect() else {
        return (0, 0);
    };
    conn.query_pointer(root(&conn, screen))
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| (i32::from(reply.root_x), i32::from(reply.root_y)))
        .unwrap_or((0, 0))
}

/// Whether a window is one of Mikuda's own, by the process that made it.
pub fn is_ours(front: &Front) -> bool {
    let Ok(window) = front.id.parse::<Window>() else {
        return false;
    };
    let Ok((conn, _)) = session::connect() else {
        return false;
    };
    property(&conn, window, "_NET_WM_PID", u32::from(AtomEnum::CARDINAL))
        .and_then(|bytes| {
            bytes
                .get(..4)
                .map(|four| u32::from_ne_bytes(four.try_into().unwrap()))
        })
        .is_some_and(|pid| pid == std::process::id())
}
