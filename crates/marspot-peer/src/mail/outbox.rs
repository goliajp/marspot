//! The outbox: what hooks and the shell left for the message process
//! while it could not be reached (`report`), read when it starts, when
//! the shell says hello, and when asked.

use std::io;

use super::control::{self, Request};
use super::daemon::Daemon;
use super::step::Input;

/// Tell the sender at `from` that message `id` to `to` was refused.
fn bounce(from: &str, to: &str, id: &str, why: &str) {
    let sent = super::courier::target(from, &super::post::live_panes())
        .and_then(|(socket, _)| crate::inbox::write(&socket, &super::drop_off::refused(to, id, why)));
    if let Err(e) = sent {
        eprintln!("marspot-peer mail: the sender of refused message {id} could not be told: {e}");
    }
}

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
                Ok(Request::Step(Input::Submit(s))) => {
                    let (id, from, to) = (s.id.clone(), s.from.clone(), s.to.clone());
                    let answer = self.request(Request::Step(Input::Submit(s)))?;
                    // its sender was told only that it was handed over
                    if let Some(why) = super::drop_off::refusal(&answer) {
                        bounce(&from, &to, &id, &why);
                    }
                }
                Ok(req @ (Request::Step(_) | Request::Turn(..))) => drop(self.request(req)?),
                Ok(_) => {}
                Err(e) => eprintln!("marspot-peer mail: an outbox line is not a report: {e}"),
            }
        }
        let _ = std::fs::remove_file(taken);
        Ok(())
    }
}
