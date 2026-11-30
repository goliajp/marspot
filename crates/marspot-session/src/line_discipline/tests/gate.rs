//! Files a test's shell programs wait on, so that the test, not a
//! clock, says when each goes on.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) struct Gate(pub(super) PathBuf);

impl Gate {
    pub(super) fn new() -> Gate {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("marspot-gate-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Gate(d)
    }

    /// Shell text that waits until `name` is opened; it gives up once
    /// the gate is gone, so nothing outlives a failed test.
    pub(super) fn wait(&self, name: &str) -> String {
        let d = self.0.display();
        format!("while [ ! -e {d}/{name} ]; do [ -d {d} ] || exit 9; sleep 0.01; done")
    }

    pub(super) fn open(&self, name: &str) {
        std::fs::write(self.0.join(name), b"").unwrap();
    }

    /// A fifo for a program that must not exec while it waits: the
    /// shell's own `read x < fifo` blocks without a process of its own.
    pub(super) fn fifo(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: mkfifo on a NUL-terminated path in this gate's directory.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {}", p.display());
        p
    }

    /// Lets the reader of `fifo` go on, once it has the fifo open.
    pub(super) fn release(&self, fifo: &std::path::Path) {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        // a write end opens only once a reader has the fifo open
        let mut w = loop {
            match std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(fifo) {
                Ok(w) => break w,
                Err(e) if e.raw_os_error() == Some(libc::ENXIO) => {}
                Err(e) => panic!("{}: {e}", fifo.display()),
            }
            assert!(std::time::Instant::now() < deadline, "nothing opened {} to read", fifo.display());
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        w.write_all(b"\n").unwrap();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
