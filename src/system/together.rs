//! Programs we start end together with us, even if we are killed. macOS has no
//! such thing of its own, so a small shell waits at a pipe that closes when we
//! are gone.

use std::{
    process::{Child, ChildStdin, Command, Stdio},
    sync::Mutex,
};

/// Open as long as we live.
static PIPES: Mutex<Vec<(Child, ChildStdin)>> = Mutex::new(Vec::new());

/// The number may belong to another program later, so its start is compared.
const WAIT: &str = r#"
trap '' INT HUP
is=$(/bin/ps -o lstart=,comm= -p "$1")
read -r _
[ -n "$is" ] && [ "$(/bin/ps -o lstart=,comm= -p "$1")" = "$is" ] && kill -9 "$1"
"#;

pub fn keep(child: &Child) {
    let mut pipes = PIPES.lock().unwrap_or_else(|e| e.into_inner());
    let waiting = Command::new("/bin/sh")
        .args(["-c", WAIT, "mikuda-wait", &child.id().to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut waiting) = waiting
        && let Some(pipe) = waiting.stdin.take()
    {
        pipes.push((waiting, pipe));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_program_ends_when_our_pipe_closes() {
        let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        keep(&child);
        // The shell looks at it first.
        std::thread::sleep(Duration::from_millis(500));
        assert!(child.try_wait().unwrap().is_none());
        PIPES.lock().unwrap().clear();
        let start = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                panic!("it went on");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
