//! The keyboard of the whole-loop tests: a PTY master the test owns.
//!
//! Those tests run against real machinery: a real zsh on a real PTY, a
//! real registry entry, the real scan, the real state machine, a real
//! signal, and the real wake path writing into the real PTY.  The
//! master fd IS the keyboard here — no window, no synthetic events,
//! nothing of the user's touched.
//!
//! What they cannot cover is claude's own behaviour on `--resume`;
//! that belongs to claude, and the byte path it arrives on is the one
//! the profile cycle has used in production every day.

use super::InjectInputProxy;

/// Wake injections land here instead of going L1 → L2 → L3, so the
/// test can assert on exactly what would reach the PTY — and then
/// actually put it there.
pub(super) struct PtyInject {
    pub(super) master: std::os::fd::RawFd,
    pub(super) sent: std::sync::Mutex<Vec<u8>>,
    /// Every hold/release the session asked for, in order — the
    /// sequence is the whole point (hold before the kill, release
    /// only once the new picture is ready).
    pub(super) holds: std::sync::Mutex<Vec<bool>>,
    /// Every "the foreground program is gone" the op sent, so a
    /// test can assert the kill was followed by one.
    pub(super) mouse_resets: std::sync::Mutex<Vec<u64>>,
}

impl InjectInputProxy for PtyInject {
    fn inject_input(&self, _sid: u64, bytes: &[u8]) -> std::io::Result<()> {
        self.sent.lock().unwrap().extend_from_slice(bytes);
        let n = unsafe { libc::write(self.master, bytes.as_ptr() as *const libc::c_void, bytes.len()) };
        (n > 0).then_some(()).ok_or_else(|| std::io::Error::other("write to pty master failed"))
    }

    fn hold_grid(&self, _sid: u64, on: bool) -> std::io::Result<()> {
        self.holds.lock().unwrap().push(on);
        Ok(())
    }

    fn paste(&self, _sid: u64, text: &str) -> std::io::Result<()> {
        // Same destination as `inject_input` for the test's
        // purposes: what matters is the bytes that reach the PTY.
        self.inject_input(0, text.as_bytes())
    }

    fn reset_mouse_reporting(&self, sid: u64) -> std::io::Result<()> {
        self.mouse_resets.lock().unwrap().push(sid);
        Ok(())
    }
}
