//! The state and its record together: an observation goes in, its
//! texts and events are on disk before the step's answer comes out.

use std::io;
use std::path::Path;

use super::event::Ms;
use super::log::Log;
use super::machine::Mail;
use super::step::{Input, NewId, Out};
use super::store::Retention;

pub struct Book {
    pub log: Log,
    pub mail: Mail,
}

impl Book {
    pub fn open(dir: &Path, retention: Retention) -> io::Result<Book> {
        let (log, mail) = Log::open(dir, retention)?;
        Ok(Book { log, mail })
    }

    /// Step, then write what the step wrote: texts first, so no event
    /// names a text that is not there, then events.  An error here
    /// leaves the state ahead of the record; the caller stops, and the
    /// next start replays the record.
    pub fn take(&mut self, mut input: Input, now: Ms, new_id: NewId<'_>) -> io::Result<Out> {
        let submit = matches!(input, Input::Submit(_));
        if let Input::Submit(s) = &mut input
            && s.refuse.is_none()
        {
            s.refuse = self.log.full(&self.mail, now, s.body.len() as u64)?;
        }
        let out = self.mail.step(input, now, new_id);
        for (id, text) in &out.bodies {
            self.log.write_body(now, id, text)?;
        }
        let new_day = self.log.append(&out.events, &self.mail)?;
        // the sender is answered only once its message is on disk
        if submit && !out.events.is_empty() {
            self.log.sync()?;
        }
        if new_day || self.log.over_cap() {
            self.log.prune(&self.mail, now, 0)?;
        }
        Ok(out)
    }

    /// Prune by age at start, and write the snapshot.
    pub fn settle(&mut self, now: Ms) -> io::Result<()> {
        self.log.prune(&self.mail, now, 0)?;
        self.log.snapshot(&self.mail)
    }
}
