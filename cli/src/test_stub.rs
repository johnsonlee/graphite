//! Test support: a stub executable a test can run the moment it is written.

use std::path::Path;
use std::process::Command;

/// Writes `script` to `path` as an executable, from a child process.
///
/// Tests of one binary run on threads of one process. A file this process writes is open
/// for writing while it writes it, and a child that another test thread forks in that
/// moment keeps a copy of the descriptor until it execs: running the file meanwhile fails
/// with ETXTBSY ("Text file busy"), however promptly the writer closed it. The shell that
/// writes the stub here is the only process that ever holds it open for writing, and it
/// has exited when this returns, so no fork of this process can hold the stub busy.
pub(crate) fn write_stub(path: &Path, script: &str) {
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"printf '%s' "$1" > "$2" && chmod 755 "$2""#)
        .arg("write-stub")
        .arg(script)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "could not write {}", path.display());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    /// The interference is real here: eight threads fork without pause while stubs are
    /// written and run at once. Written by this process (`std::fs::write`, then a mode
    /// change), a stub fails to run in most rounds of this loop; written by `write_stub`
    /// it cannot.
    #[test]
    fn a_stub_runs_the_moment_it_is_written_while_other_threads_fork() {
        let root = std::env::temp_dir().join(format!("graphite-stub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let forkers: Vec<_> = (0..8)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        Command::new("/bin/sh").args(["-c", ":"]).status().unwrap();
                    }
                })
            })
            .collect();
        let mut failures = Vec::new();
        for round in 0..200 {
            let stub = root.join(format!("stub-{round}"));
            write_stub(&stub, "#!/bin/sh\nprintf '%s' \"$1\\n\"\n");
            match Command::new(&stub).arg("a\\b").output() {
                Ok(output) if output.stdout == b"a\\b\\n" => {}
                other => failures.push(format!("round {round}: {other:?}")),
            }
        }
        stop.store(true, Ordering::Relaxed);
        for forker in forkers {
            forker.join().unwrap();
        }
        std::fs::remove_dir_all(&root).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
    }
}
