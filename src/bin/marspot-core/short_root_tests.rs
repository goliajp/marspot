//! The sandbox's state root: short enough for a socket path, and its
//! log shown when a test fails, since the directory goes with the test.

/// A state root with a short path.  An L3 binds its socket at
/// `<root>/sessions/<id>/sock`, macOS caps a socket path at 104
/// bytes, and the per-user temp dir alone is half of that: under
/// it the L3 dies at `uds_bind_failed` before it registers.
pub(super) struct ShortRoot(pub(super) std::path::PathBuf);

/// The most of the log's last lines a failing test prints.
const LOG_TAIL_LINES: usize = 80;

impl ShortRoot {
    pub(super) fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::path::PathBuf::from(format!(
            "/tmp/mspt-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for ShortRoot {
    fn drop(&mut self) {
        // the L3s log here, and a runner keeps nothing of the directory
        if std::thread::panicking() {
            // eprint! panics when stderr is gone, and a second panic in a
            // drop during unwinding aborts the test process
            use std::io::Write;
            let tail = log_tail(&self.0.join("logs").join("marspot.log"));
            let _ = std::io::stderr().write_all(tail.as_bytes());
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn log_tail(path: &std::path::Path) -> String {
    // bytes, not a string: a log a killed writer cut mid-character still shows
    let Ok(bytes) = std::fs::read(path) else {
        return format!("no sandbox log at {}\n", path.display());
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let tail = &lines[lines.len().saturating_sub(LOG_TAIL_LINES)..];
    format!("sandbox log, last {} of {} lines:\n{}\n", tail.len(), lines.len(), tail.join("\n"))
}

#[test]
fn a_failing_test_is_shown_the_end_of_the_sandbox_log() {
    let root = ShortRoot::new();
    let log = root.0.join("marspot.log");
    let text: String = (0..LOG_TAIL_LINES + 5).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&log, text).unwrap();
    let got = log_tail(&log);
    assert!(got.starts_with(&format!("sandbox log, last {LOG_TAIL_LINES} of {} lines:", LOG_TAIL_LINES + 5)), "{got}");
    assert!(!got.contains("line 4\n") && got.contains("line 5\n"), "{got}");
    assert!(log_tail(&root.0.join("none")).starts_with("no sandbox log"));
    // cut in the middle of a three-byte character
    std::fs::write(&log, b"first\nhalf \xE2\x82\n").unwrap();
    let got = log_tail(&log);
    assert!(got.contains("first\nhalf \u{FFFD}"), "{got}");
}
