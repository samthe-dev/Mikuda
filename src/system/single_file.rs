//! One Mikuda at a time, by a locked file, and a way for a second start to
//! close the first: it leaves a note beside the lock.
//!
//! Only files, so the tests run on every system.

#![cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]

use std::{fs, fs::File, path::Path};

use crate::system::CloseAsked;

/// `None` if Mikuda is running already. With `close` that one is told to quit.
pub fn claim_in(folder: &Path, close: bool) -> Option<CloseAsked> {
    fs::create_dir_all(folder).ok()?;
    let note = folder.join("close.asked");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join("running.lock"))
        .ok()?;
    if lock.try_lock().is_err() {
        if close {
            let _ = fs::write(&note, b"");
        }
        return None;
    }
    // A note left from before was not meant for this start.
    let _ = fs::remove_file(&note);
    // The file stays open and locked as long as Mikuda runs; the system
    // lets go of it when Mikuda ends, however it ends.
    Some(Box::new(move || {
        let _keep = &lock;
        fs::remove_file(&note).is_ok()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_is_refused_and_can_close_the_first() {
        let folder = tempfile::tempdir().unwrap();
        let asked = claim_in(folder.path(), false).unwrap();
        assert!(!asked());
        assert!(claim_in(folder.path(), false).is_none());
        assert!(!asked());
        assert!(claim_in(folder.path(), true).is_none());
        assert!(asked());
        assert!(!asked(), "told once");
        drop(asked);
        assert!(
            claim_in(folder.path(), false).is_some(),
            "free once it ended"
        );
    }
}
