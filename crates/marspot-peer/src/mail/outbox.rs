//! The outbox: what hooks and the shell left for the message process
//! while it could not be reached (`report`), read when it starts, when
//! the shell says hello, and when asked.

use std::io;

use super::control::{self, Request};
use super::daemon::Daemon;

impl Daemon {
    /// What hooks and the shell left in the outbox while this process
    /// could not be reached, taken as if it had come now.
    pub(super) fn read_outbox(&mut self) -> io::Result<()> {
        let Some(path) = self.outbox.clone() else { return Ok(()) };
        let taken = path.with_extension("taking");
        // a process that stopped while reading left the rest there; the
        // next rename would put the outbox over it.  What it had taken
        // already is taken again, which every report allows
        if taken.exists() {
            self.take_outbox(&taken)?;
        }
        if std::fs::rename(&path, &taken).is_ok() {
            self.take_outbox(&taken)?;
        }
        Ok(())
    }

    fn take_outbox(&mut self, taken: &std::path::Path) -> io::Result<()> {
        let text = std::fs::read_to_string(taken).unwrap_or_default();
        for line in text.lines() {
            match control::parse(line) {
                Ok(req @ (Request::Step(_) | Request::Turn(..))) => drop(self.request(req)?),
                Ok(_) => {}
                Err(e) => eprintln!("marspot-peer mail: an outbox line is not a report: {e}"),
            }
        }
        let _ = std::fs::remove_file(taken);
        Ok(())
    }
}
