//! What Mikuda shows on screen, so its own pictures can paint over it.
//!
//! Screen recorders see Mikuda. Mikuda's own pictures must not: the brain
//! would see the character, and a moving bar would look like the screen
//! changing. Only Mikuda's real pixels are covered, never the empty parts
//! of its windows, so an arrow hides no more than the arrow.
//!
//! Plain pixels only, so the tests run on every system.

#![cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]

use std::sync::{Mutex, MutexGuard};

use super::Piece;
use crate::screen::{Monitor, Picture};

struct Shown {
    piece: Piece,
    /// Top left, on all monitors.
    at: (i32, i32),
    width: i32,
    height: i32,
    /// True where the picture is not see-through.
    mask: Vec<bool>,
}

static SHOWN: Mutex<Vec<Shown>> = Mutex::new(Vec::new());

fn shown() -> MutexGuard<'static, Vec<Shown>> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece is on screen at `at` with this picture, or moved there.
pub fn show(piece: Piece, at: (i32, i32), picture: &Picture) {
    let mask: Vec<bool> = picture
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[3] > 0)
        .collect();
    let mut list = shown();
    list.retain(|s| s.piece != piece);
    if mask.contains(&true) {
        list.push(Shown {
            piece,
            at,
            width: picture.width,
            height: picture.height,
            mask,
        });
    }
}

pub fn hide(piece: Piece) {
    shown().retain(|s| s.piece != piece);
}

/// Paint over every piece on this monitor's picture.
pub fn cover(monitor: &Monitor, picture: &mut Picture) {
    for s in shown().iter() {
        let at = (s.at.0 - monitor.area.x, s.at.1 - monitor.area.y);
        picture.cover(at, s.width, s.height, &s.mask);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::{COVER, Rect, same_inside, same_picture};

    fn monitor(x: i32) -> Monitor {
        Monitor {
            id: "test".into(),
            area: Rect {
                x,
                y: 0,
                width: 10,
                height: 10,
            },
            dpi: 96,
        }
    }

    /// 3 by 2, solid except the top right.
    fn piece_picture() -> Picture {
        let mut picture = Picture::plain(3, 2, 200);
        picture.pixels[2 * 4 + 3] = 0;
        picture
    }

    fn pixel(picture: &Picture, x: i32, y: i32) -> [u8; 4] {
        let i = ((y * picture.width + x) * 4) as usize;
        picture.pixels[i..i + 4].try_into().unwrap()
    }

    // One test, as they share the list of what is shown.
    #[test]
    fn mikuda_is_painted_over_and_comparisons_skip_it() {
        show(Piece::Pill, (14, 3), &piece_picture());
        // On the second monitor, which starts at x 10.
        let mut picture = Picture::plain(10, 10, 50);
        cover(&monitor(10), &mut picture);
        assert_eq!(pixel(&picture, 4, 3), COVER);
        assert_eq!(pixel(&picture, 5, 4), COVER);
        assert_eq!(pixel(&picture, 6, 3), [50; 4], "see-through stays");
        assert_eq!(pixel(&picture, 3, 3), [50; 4]);
        assert!(picture.is_covered(4, 3) && !picture.is_covered(6, 3));

        // Not on the first monitor.
        let mut other = Picture::plain(10, 10, 50);
        cover(&monitor(0), &mut other);
        assert!(other.covered.is_empty());

        // Mikuda moved: the screen itself did not change.
        let before = picture.clone();
        show(Piece::Pill, (16, 6), &piece_picture());
        let mut after = Picture::plain(10, 10, 50);
        cover(&monitor(10), &mut after);
        assert!(same_picture(&before, &after));
        let whole = Rect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        };
        assert!(same_inside(&before, &after, whole));

        // A real change outside Mikuda still counts.
        after.pixels[0] = 99;
        assert!(!same_picture(&before, &after));

        hide(Piece::Pill);
        let mut gone = Picture::plain(10, 10, 50);
        cover(&monitor(10), &mut gone);
        assert!(gone.covered.is_empty());
        assert!(same_picture(&gone, &Picture::plain(10, 10, 50)));
    }
}
