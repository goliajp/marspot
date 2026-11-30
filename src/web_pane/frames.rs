//! What a web pane makes of the frames it is sent: the version answers
//! of both hellos, and which list commits of the content process it
//! takes and which list buffers it hands back.  No I/O here; the other
//! side of the display channel is untrusted, so every commit is checked
//! before the list it names is copied, and the copy is checked again by
//! the compositor before any entry of it is drawn.

use madcawl_wire::display::{Commit, CommitError};
use madcawl_wire::display_list::ListSurface;
use madcawl_wire::{display_list, host, Frame, Hello, Outcome, Range};

/// Bad frames in a row before the channel is closed, which ends the
/// content process on the host's side.
pub const BAD_IN_A_ROW: u32 = 3;

/// The display channel versions this build speaks: lists only.  A host
/// whose content process draws pixels (version 3 and older) is told its
/// version is not in range, and the pane says so.
pub const DISPLAY_RANGE: Range = Range::new(display_list::SINCE, display_list::SINCE);

/// Why the other side of a hello is not spoken to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unspoken {
    /// Its newest version is older than ours; `None` when it answered
    /// with a refusal, as a host from before the hello does.
    TooOld(Option<Range>),
    TooNew(Range),
    /// Not a hello at all, or one with bad fields.
    Bad(String),
}

/// The version agreed from the answer `f` to a hello of `ours`.
pub fn hello_answer(f: &Frame, kind: u16, ours: Range) -> Result<u32, Unspoken> {
    if host::refusal(f).is_some() {
        return Err(Unspoken::TooOld(None));
    }
    if f.kind != kind {
        return Err(Unspoken::Bad(format!("a frame of kind {} for the hello", f.kind)));
    }
    let theirs = Hello::from_frame(f).map_err(|e| Unspoken::Bad(e.to_string()))?;
    match ours.negotiate(theirs.range) {
        // the answer must name the version, and it must be one we speak
        Outcome::Agreed(v) if theirs.version == Some(v) => Ok(v),
        Outcome::Agreed(_) => Err(Unspoken::Bad(format!("the answer names version {:?}", theirs.version))),
        Outcome::PeerTooOld(r) => Err(Unspoken::TooOld(Some(r))),
        Outcome::PeerTooNew(r) => Err(Unspoken::TooNew(r)),
    }
}

/// What to do with one frame from the content process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Copy and check the list in buffer `buffer`, written for `commit`.
    Take(Commit),
    /// Not taken and not held against the peer: a commit for a surface
    /// sent before this one, or a kind this build does not know.
    Pass,
    /// Not taken, and counted; `close` once there were too many.
    Refused { why: &'static str, close: bool },
}

/// The display end's side of one list surface: the last commit taken,
/// the list shown (its buffer and commit) and bad frames in a row.
pub struct Commits {
    surface: ListSurface,
    last: u64,
    showing: Option<(u32, u64)>,
    bad: u32,
}

impl Commits {
    pub fn new(surface: ListSurface) -> Commits {
        Commits { surface, last: 0, showing: None, bad: 0 }
    }

    pub fn surface(&self) -> &ListSurface {
        &self.surface
    }

    /// Judge `f`; `generation(i)` reads list buffer `i`'s generation,
    /// which the content process sets to the commit's sequence once the
    /// list is written.
    pub fn take(&mut self, f: &Frame, generation: impl Fn(usize) -> u64) -> Verdict {
        if f.kind != madcawl_wire::display::kind::COMMIT {
            return Verdict::Pass;
        }
        let reading = self.showing.map(|s| s.0);
        let checked = Commit::from_frame(f).map_err(|_| "malformed").and_then(|c| match self.surface.check(&c, self.last, reading) {
            Err(CommitError::Epoch) => Ok(None),
            Err(e) => Err(why(e)),
            Ok(()) if generation(c.buffer as usize) != c.seq => Err("list not marked written"),
            Ok(()) => Ok(Some(c)),
        });
        match checked {
            Ok(None) => Verdict::Pass,
            Ok(Some(c)) => {
                self.last = c.seq;
                Verdict::Take(c)
            }
            Err(why) => self.refuse(why),
        }
    }

    /// The list of `c` passed the compositor's check and is shown from
    /// now on: the commit whose list it replaces, to release.
    pub fn shown(&mut self, c: &Commit) -> Option<u64> {
        self.bad = 0;
        self.showing.replace((c.buffer, c.seq)).map(|s| s.1)
    }

    /// The list of a commit taken failed the compositor's check; the
    /// caller releases its buffer, which nothing reads.
    pub fn refuse(&mut self, why: &'static str) -> Verdict {
        self.bad += 1;
        Verdict::Refused { why, close: self.bad >= BAD_IN_A_ROW }
    }
}

fn why(e: CommitError) -> &'static str {
    match e {
        CommitError::Epoch => "an earlier surface",
        CommitError::Seq => "sequence not after the last",
        CommitError::NoBuffer => "no such buffer",
        CommitError::Busy => "the list being shown",
        CommitError::Dirty => "dirty rectangle outside the view",
        CommitError::Doc => "document size out of range",
    }
}

/// A pane's page size in CSS px and its view's in device pixels, for a
/// pane `w` by `h` device pixels at `scale` hundredths: the page as
/// large as fits, the view exactly its size.
pub fn page_size(w: f64, h: f64, scale: u32) -> Option<((u32, u32), (u32, u32))> {
    let s = f64::from(scale) / 100.0;
    let css = |px: f64| (px / s).floor();
    let (cw, ch) = (css(w), css(h));
    if !(cw >= 1.0 && ch >= 1.0) {
        return None;
    }
    let px = |c: f64| (c * s).floor() as u32;
    let (pw, ph) = (px(cw), px(ch));
    let max = madcawl_wire::MAX_SIDE;
    if pw == 0 || ph == 0 || pw > max || ph > max {
        return None;
    }
    Some(((cw as u32, ch as u32), (pw, ph)))
}

#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
