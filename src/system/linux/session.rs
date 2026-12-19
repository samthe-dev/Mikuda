//! Which kind of desktop this is: X11, Wayland only, or none.
//!
//! The settings can lie: a Wayland desktop often runs X11 beside it for old
//! programs, and old settings can point at a display that is gone. So this
//! asks the X11 server itself and only trusts the answer it gets. Mikuda
//! needs X11 on Linux for now; on Wayland it can talk but not use the screen.

use std::sync::OnceLock;

use x11rb::rust_connection::RustConnection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    /// An X11 server answered. The screen can be used once it is built.
    X11,
    /// A Wayland desktop with no X11 server Mikuda may use.
    WaylandOnly,
    /// No desktop display at all, for example over SSH or in a container.
    NoDisplay,
}

impl Session {
    /// Why the screen cannot be used, in words for the user.
    pub fn trouble(self) -> &'static str {
        match self {
            Session::X11 => "That is not built on Linux yet.",
            Session::WaylandOnly => {
                "This is a Wayland session. Mikuda needs an X11 session on \
                 Linux for now: log out and choose the X11 session."
            }
            Session::NoDisplay => {
                "There is no desktop display here, so Mikuda cannot use the screen."
            }
        }
    }
}

/// The session, worked out once. Connecting and leaving again can make some
/// X11 servers restart, so this is not asked again and again.
pub fn session() -> Session {
    static SESSION: OnceLock<Session> = OnceLock::new();
    *SESSION.get_or_init(detect)
}

fn detect() -> Session {
    let display = std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty());
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty());
    let kind = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    // Only connect when a display is named: with none, there is nothing to
    // ask, and guessing a display number could reach somebody else's screen.
    let answered = display && RustConnection::connect(None).is_ok();
    classify(display, wayland, &kind, answered)
}

/// The decision on its own, so it can be tested without a desktop.
fn classify(display: bool, wayland: bool, kind: &str, answered: bool) -> Session {
    if answered {
        // Even on a Wayland desktop, an answering X11 server is the one
        // Mikuda can use. It reaches the programs that run on X11.
        return Session::X11;
    }
    if wayland || kind == "wayland" {
        return Session::WaylandOnly;
    }
    let _ = display;
    Session::NoDisplay
}

/// A new connection to the X11 server, and which screen is the main one.
/// Each part that talks to the server keeps its own connection: the watcher
/// especially must not share one, or it can deadlock the rest.
// The screen pieces use this from the next phase on.
#[allow(dead_code)]
pub fn connect() -> Result<(RustConnection, usize), String> {
    match session() {
        Session::X11 => {
            RustConnection::connect(None).map_err(|_| "The X11 server did not answer.".to_string())
        }
        other => Err(other.trouble().into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answering_x11_server_wins() {
        assert_eq!(classify(true, false, "x11", true), Session::X11);
        // XWayland beside a Wayland desktop still counts as usable X11.
        assert_eq!(classify(true, true, "wayland", true), Session::X11);
    }

    #[test]
    fn wayland_without_x11_is_named() {
        assert_eq!(
            classify(false, true, "wayland", false),
            Session::WaylandOnly
        );
        assert_eq!(classify(true, true, "wayland", false), Session::WaylandOnly);
        assert_eq!(
            classify(false, false, "wayland", false),
            Session::WaylandOnly
        );
    }

    #[test]
    fn no_desktop_is_named() {
        assert_eq!(classify(false, false, "", false), Session::NoDisplay);
        assert_eq!(classify(false, false, "tty", false), Session::NoDisplay);
        // A named display that does not answer is not a usable screen.
        assert_eq!(classify(true, false, "x11", false), Session::NoDisplay);
    }

    #[test]
    fn every_session_says_why() {
        for session in [Session::X11, Session::WaylandOnly, Session::NoDisplay] {
            assert!(!session.trouble().is_empty());
        }
    }
}
