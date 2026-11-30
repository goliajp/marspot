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
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
