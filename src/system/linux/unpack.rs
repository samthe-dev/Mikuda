//! Taking named files out of an archive with the system's own `tar`,
//! which reads .tar.gz and .tar.bz2. Only the files named come out.

use std::{
    path::Path,
    process::{Command, Stdio},
};

pub fn unpack(archive: &Path, names: &[String], into: &Path) -> Result<(), String> {
    // Never one from the search path.
    let tar = ["/usr/bin/tar", "/bin/tar"]
        .into_iter()
        .find(|tar| Path::new(tar).is_file())
        .ok_or("This Linux has no tar to unpack the files with.")?;
    let done = Command::new(tar)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(into)
        .args(names)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if done.is_ok_and(|status| status.success()) {
        Ok(())
    } else {
        Err("I could not unpack the files. Is the disk full?".into())
    }
}
