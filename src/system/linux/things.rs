//! What is in a window, as text: buttons, links, fields and the like,
//! with their names and places. Asked through AT-SPI, the accessibility
//! tree every GTK and Qt app already keeps, on its own thread so a slow
//! app cannot hold anything up.
//!
//! The tree is only as good as the app keeps it. A canvas or a game may
//! say almost nothing; then the picture is what Mikuda goes by, as on
//! Windows when UI Automation has nothing to say.

use std::{
    sync::{OnceLock, mpsc},
    thread,
    time::Duration,
};

use zbus::{
    blocking::{Connection, Proxy, connection::Builder},
    zvariant::OwnedObjectPath,
};

use crate::{
    screen::Rect,
    system::{Front, Thing},
};

/// Longer than one name, as a whole window has many. Pages can be slow.
const WAIT: Duration = Duration::from_millis(700);
const NAME_WAIT: Duration = Duration::from_millis(150);
/// More than this is noise for a model, and slow to send.
const AT_MOST: usize = 400;
/// A tree walk that visits more than this is a page that never ends.
const VISIT_AT_MOST: usize = 6000;

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const HYPERLINK: &str = "org.a11y.atspi.Hyperlink";

/// One thing in the tree: which app said it, and where it lives there.
type Ref = (String, OwnedObjectPath);

enum Ask {
    Things(Front, mpsc::Sender<Option<Vec<Thing>>>),
    At(i32, i32, mpsc::Sender<(Option<String>, Option<Rect>)>),
}

static ASK: OnceLock<mpsc::Sender<Ask>> = OnceLock::new();

fn ask() -> &'static mpsc::Sender<Ask> {
    ASK.get_or_init(|| {
        let (send, asked) = mpsc::channel::<Ask>();
        thread::Builder::new()
            .name("things".into())
            .spawn(move || run(asked))
            .ok();
        send
    })
}

/// `None` if the window is not known, or answers too slowly.
pub fn in_window(front: &Front) -> Option<Vec<Thing>> {
    let (answer, wait) = mpsc::channel();
    ask().send(Ask::Things(front.clone(), answer)).ok()?;
    wait.recv_timeout(WAIT).ok()?
}

pub fn at(x: i32, y: i32) -> Option<String> {
    let (answer, wait) = mpsc::channel();
    ask().send(Ask::At(x, y, answer)).ok()?;
    wait.recv_timeout(NAME_WAIT).ok()?.0
}

pub fn area(x: i32, y: i32) -> Option<Rect> {
    let (answer, wait) = mpsc::channel();
    ask().send(Ask::At(x, y, answer)).ok()?;
    wait.recv_timeout(NAME_WAIT).ok()?.1
}

fn run(asked: mpsc::Receiver<Ask>) {
    let mut bus: Option<Connection> = None;
    for ask in asked {
        if bus.is_none() {
            bus = connect();
        }
        let Some(conn) = bus.as_ref() else {
            match ask {
                Ask::Things(_, answer) => {
                    let _ = answer.send(None);
                }
                Ask::At(_, _, answer) => {
                    let _ = answer.send((None, None));
                }
            }
            continue;
        };
        match ask {
            Ask::Things(front, answer) => {
                let _ = answer.send(things(conn, &front));
            }
            Ask::At(x, y, answer) => {
                let _ = answer.send(at_point(conn, x, y));
            }
        }
    }
}

/// The accessibility bus has its own address, asked from the session bus.
fn connect() -> Option<Connection> {
    let address = std::env::var("AT_SPI_BUS_ADDRESS").ok().or_else(|| {
        let session = Connection::session().ok()?;
        let proxy = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus").ok()?;
        proxy.call::<_, _, String>("GetAddress", &()).ok()
    })?;
    Builder::address(address.as_str())
        .ok()?
        .method_timeout(Duration::from_millis(500))
        .build()
        .ok()
}

fn call<T>(
    conn: &Connection,
    at: &Ref,
    interface: &str,
    method: &str,
    body: &(impl serde::Serialize + zbus::zvariant::DynamicType),
) -> Option<T>
where
    T: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    Proxy::new(conn, at.0.as_str(), at.1.as_str(), interface)
        .ok()?
        .call(method, body)
        .ok()
}

fn children(conn: &Connection, at: &Ref) -> Vec<Ref> {
    call(conn, at, ACCESSIBLE, "GetChildren", &()).unwrap_or_default()
}

fn name_of(conn: &Connection, at: &Ref) -> String {
    Proxy::new(conn, at.0.as_str(), at.1.as_str(), ACCESSIBLE)
        .ok()
        .and_then(|proxy| proxy.get_property::<String>("Name").ok())
        .unwrap_or_default()
}

fn role_of(conn: &Connection, at: &Ref) -> String {
    call(conn, at, ACCESSIBLE, "GetRoleName", &()).unwrap_or_default()
}

fn extents(conn: &Connection, at: &Ref) -> Option<Rect> {
    // 0 is screen coordinates.
    let (x, y, width, height): (i32, i32, i32, i32) =
        call(conn, at, COMPONENT, "GetExtents", &(0u32,))?;
    (width > 0 && height > 0).then_some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn interfaces(conn: &Connection, at: &Ref) -> Vec<String> {
    call(conn, at, ACCESSIBLE, "GetInterfaces", &()).unwrap_or_default()
}

/// Every app's windows, as the registry lists them.
fn frames(conn: &Connection) -> Vec<Ref> {
    let registry: Ref = (
        "org.a11y.atspi.Registry".to_string(),
        OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root").unwrap(),
    );
    let mut frames = Vec::new();
    for app in children(conn, &registry) {
        for window in children(conn, &app) {
            frames.push(window);
        }
    }
    frames
}

/// The frame that is the front window: same title first, then the one
/// covering the front window's middle.
fn front_frame(conn: &Connection, front: &Front) -> Option<Ref> {
    let frames = frames(conn);
    // The same title can be open twice; the place tells them apart.
    if let Some(frame) = frames.iter().find(|frame| {
        extents(conn, frame).is_some_and(|area| {
            area.x == front.area.x
                && area.y == front.area.y
                && area.width == front.area.width
                && area.height == front.area.height
        })
    }) {
        return Some(frame.clone());
    }
    if let Some(frame) = frames
        .iter()
        .find(|frame| !front.title.is_empty() && name_of(conn, frame) == front.title)
    {
        return Some(frame.clone());
    }
    let (cx, cy) = (
        front.area.x + front.area.width / 2,
        front.area.y + front.area.height / 2,
    );
    frames
        .into_iter()
        .find(|frame| extents(conn, frame).is_some_and(|area| area.contains(cx, cy)))
}

/// The kinds worth naming to a model, in its words. AT-SPI role names in,
/// the same words Windows uses out.
fn kind(role: &str) -> Option<&'static str> {
    Some(match role {
        "push button" | "toggle button" => "button",
        "link" => "link",
        "entry" | "password text" | "text" => "field",
        "combo box" | "list box" => "choice",
        "check box" => "check box",
        "radio button" => "option",
        "menu item" | "check menu item" | "radio menu item" => "menu item",
        "page tab" => "tab",
        "list item" => "list item",
        "tree item" => "tree item",
        "table cell" => "cell",
        "slider" | "spin button" => "slider",
        "label" | "static" | "heading" | "paragraph" => "text",
        _ => return None,
    })
}

/// Where a link goes, or the page a browser shows. Never what is in any
/// other field: that may be private.
fn address(conn: &Connection, at: &Ref, kind: &str, name: &str) -> Option<String> {
    let bar = kind == "field" && name.to_lowercase().contains("address");
    if kind == "link" && interfaces(conn, at).iter().any(|i| i == HYPERLINK) {
        let uri: String = call(conn, at, HYPERLINK, "GetURI", &(0i32,))?;
        let uri = uri.trim().to_string();
        return (!uri.is_empty()).then_some(uri);
    }
    if bar && interfaces(conn, at).iter().any(|i| i == TEXT) {
        let text: String = call(conn, at, TEXT, "GetText", &(0i32, -1i32))?;
        let text = text.trim().to_string();
        return (!text.is_empty()).then_some(text);
    }
    None
}

/// Its own shortcut, such as Ctrl+S, if the app gives one. AT-SPI writes
/// it as `<Control>s`; a model reads `Ctrl+S`.
fn keys(conn: &Connection, at: &Ref) -> Option<String> {
    if !interfaces(conn, at).iter().any(|i| i == ACTION) {
        return None;
    }
    let actions: Vec<(String, String, String)> = call(conn, at, ACTION, "GetActions", &())?;
    let binding = actions
        .into_iter()
        .map(|(_, _, binding)| binding)
        .find(|binding| !binding.trim().is_empty())?;
    let mut keys = binding
        .replace("<Control>", "Ctrl+")
        .replace("<Primary>", "Ctrl+")
        .replace("<Alt>", "Alt+")
        .replace("<Shift>", "Shift+")
        .replace("<Super>", "Win+")
        .replace("<Meta>", "Win+");
    if let Some(last) = keys.chars().last()
        && last.is_ascii_lowercase()
        && keys.len() > 1
    {
        keys.replace_range(keys.len() - 1.., &last.to_ascii_uppercase().to_string());
    }
    (!keys.trim().is_empty()).then_some(keys)
}

fn things(conn: &Connection, front: &Front) -> Option<Vec<Thing>> {
    let frame = front_frame(conn, front)?;
    let mut things = Vec::new();
    let mut visited = 0usize;
    let mut stack = vec![(frame, 0usize)];
    while let Some((at, depth)) = stack.pop() {
        visited += 1;
        if visited > VISIT_AT_MOST || things.len() >= AT_MOST {
            break;
        }
        let role = role_of(conn, &at);
        if let Some(kind) = kind(&role)
            && let Some(area) = extents(conn, &at)
        {
            let name = name_of(conn, &at);
            let address = address(conn, &at, kind, &name);
            let keys = keys(conn, &at);
            things.push(Thing {
                kind,
                name,
                address,
                keys,
                area,
            });
        }
        if depth < 24 {
            // Children in the order the app lists them.
            let mut kids = children(conn, &at);
            kids.reverse();
            stack.extend(kids.into_iter().map(|kid| (kid, depth + 1)));
        }
    }
    Some(things)
}

/// The deepest thing at a place, and its name and box. A window's title
/// is not the name of what was clicked.
fn at_point(conn: &Connection, x: i32, y: i32) -> (Option<String>, Option<Rect>) {
    let Some(frame) = frames(conn)
        .into_iter()
        .find(|frame| extents(conn, frame).is_some_and(|area| area.contains(x, y)))
    else {
        return (None, None);
    };
    let mut at = frame;
    for _ in 0..32 {
        let child: Option<Ref> = call(conn, &at, COMPONENT, "GetAccessibleAtPoint", &(x, y, 0u32));
        match child {
            Some(child) if child != at && !child.1.as_str().contains("null") => at = child,
            _ => break,
        }
    }
    let area = extents(conn, &at);
    let name = name_of(conn, &at);
    if !name.trim().is_empty() {
        return (Some(name), area);
    }
    // Its parent's name, when it has none of its own.
    let parent: Option<Ref> = Proxy::new(conn, at.0.as_str(), at.1.as_str(), ACCESSIBLE)
        .ok()
        .and_then(|proxy| proxy.get_property::<Ref>("Parent").ok());
    if let Some(parent) = parent {
        let role = role_of(conn, &parent);
        if !matches!(role.as_str(), "frame" | "window" | "panel" | "application") {
            let name = name_of(conn, &parent);
            if !name.trim().is_empty() {
                return (Some(name), area);
            }
        }
    }
    (None, area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_become_the_models_words() {
        assert_eq!(kind("push button"), Some("button"));
        assert_eq!(kind("entry"), Some("field"));
        assert_eq!(kind("link"), Some("link"));
        assert_eq!(kind("frame"), None);
        assert_eq!(kind("filler"), None);
    }
}
