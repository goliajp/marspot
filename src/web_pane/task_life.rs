//! A web pane's page across the ends of the processes that hold it.
//! When its content process ends (the host says `PANE_LOST`, or the
//! display channel hangs up) the pane keeps showing the last picture
//! with a note over it and asks the host to open the page again, at the
//! address it last had and scrolled to where it was.  When the host
//! itself goes, the pane connects again, which has the shell start a
//! new host, and opens the page there the same way.  Pages lost
//! `BRAKE_LOSSES` times within `BRAKE_WINDOW` are not opened again: the
//! pane says so instead.  A pane that closes closes its page on the host,
//! which would otherwise keep it for a display end that never comes.

use std::collections::VecDeque;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use madcawl_wire::host::{self, PaneLost, PaneOpen, PaneOpened};
use madcawl_wire::{display, Frame, Hello};

use super::frames::DISPLAY_RANGE;
use super::link::{failed, End, Link};
use super::registry;
use super::task::{connect, Live, Phase, Task};
use super::Note;

pub const BRAKE_LOSSES: usize = 3;
pub const BRAKE_WINDOW: Duration = Duration::from_secs(60);

/// Count a loss at `now`; whether the brake holds: `BRAKE_LOSSES` of
/// them within `BRAKE_WINDOW`.
pub fn brake(losses: &mut VecDeque<Instant>, now: Instant) -> bool {
    losses.push_back(now);
    while losses.front().is_some_and(|&t| now.saturating_duration_since(t) > BRAKE_WINDOW) {
        losses.pop_front();
    }
    losses.len() >= BRAKE_LOSSES
}

/// A pane given up on closes its page on the host, which would otherwise
/// keep it for a claim; one whose core was killed does not get here, and
/// the core that takes over claims it.
impl Drop for Task {
    fn drop(&mut self) {
        if let Some(p) = self.page.take().filter(|_| self.keeps) {
            // a host that cannot be told has ended, and its pages with it
            let _ = self.host.send(&host::pane_close(p), &[]);
        }
    }
}

impl Task {
    /// The pane closed: its page closes on the host (`drop`) and it
    /// leaves the record.
    pub(super) fn closed(&mut self, e: End) -> End {
        registry::remove(self.open.session);
        e
    }

    /// What the host said while the page is shown: how the page was
    /// lost, when the host says it was.
    pub(super) fn host_said(&mut self) -> Result<Option<String>, End> {
        if !matches!(self.phase, Phase::Live(_) | Phase::DisplayHello) {
            return Ok(None);
        }
        let mut lost = None;
        while let Some(f) = self.host.ready()? {
            if let Ok(l) = PaneLost::from_frame(&f)
                && Some(l.page) == self.page
            {
                lost = Some(format!("its content process ended: {}", l.why));
            }
        }
        self.host.fds.clear();
        Ok(lost)
    }

    fn braked(&mut self, why: &str, now: Instant) -> Option<End> {
        let session = self.open.session;
        crate::lx_event!("WEB_PANE_LOST", why, session = session, page = self.page.unwrap_or(0), url = &self.open.url);
        brake(&mut self.losses, now).then(|| {
            let n = BRAKE_LOSSES;
            let secs = BRAKE_WINDOW.as_secs();
            crate::lx_warn!("web_pane.brake", why, session = session, losses = n);
            End::Failed(Note::Failed(format!("{why}; the page was lost {n} times within {secs} s and is not opened again")))
        })
    }

    /// The page's content process ended: open the page again.  A pane
    /// the brake stopped keeps its record, so a core that takes over
    /// opens its page anew.
    pub(super) fn lose(&mut self, why: &str, now: Instant) -> Result<(), End> {
        let braked = self.braked(why, now);
        if let Some(p) = self.page.take().filter(|_| self.keeps) {
            // a host gone too is seen at the next wake, its hang-up
            let _ = self.host.send(&host::pane_close(p), &[]);
        }
        if let Some(e) = braked {
            return Err(e);
        }
        self.keep_view();
        self.shared.set_note(Note::Lost(why.to_owned()));
        let _ = self.host.send(&self.open_frame(), &[]);
        self.phase = Phase::Opening { claim: None };
        Ok(())
    }

    /// The host connection broke: connect again, which starts a host,
    /// and open the page there.
    pub(super) fn host_gone(&mut self, e: End, now: Instant) -> Result<(), End> {
        let why = format!("the madcawl host went away ({})", super::link::why(&e));
        if let Some(e) = self.braked(&why, now) {
            return Err(e);
        }
        // the host's pages went with it
        self.page = None;
        self.keep_view();
        self.shared.set_note(Note::Lost(why));
        self.host = connect(&self.open.socket)?;
        self.phase = Phase::HostHello;
        Ok(())
    }

    /// Keep the view of the page shown, for the next page to be drawn
    /// into, and where it was scrolled to and its size, to open the next
    /// at.  The picture last published stays shown meanwhile.
    fn keep_view(&mut self) {
        self.ch = None;
        let Phase::Live(live) = std::mem::replace(&mut self.phase, Phase::HostHello) else { return };
        let Live { mut view, px, scale, .. } = *live;
        view.unbind();
        self.open.restore = view.scroll.css();
        if let Some((css, px)) = super::frames::page_size(f64::from(px.0), f64::from(px.1), scale) {
            (self.open.css, self.open.px, self.open.scale) = (css, px, scale);
        }
        self.kept = Some(view);
    }
}

/// Opening the page: the frame that asks for it and the host's answer.
impl Task {
    /// The `PANE_OPEN` for this pane's page, at its address, size and
    /// offset now.
    pub(super) fn open_frame(&self) -> Frame {
        let o = &self.open;
        PaneOpen { session: o.session, url: o.url.clone(), width: o.css.0, height: o.css.1, scale: o.scale }.frame()
    }

    pub(super) fn opened(&mut self, opened: PaneOpened, claim: Option<u32>) -> Result<(), End> {
        if self.host.fds.len() != 1 {
            return Err(failed("the host's answer", "no display channel came with it"));
        }
        let o = &self.open;
        // the host is not trusted to answer for the pane and page asked for
        if opened.session != o.session || claim.is_some_and(|p| p != opened.page) {
            let (s, p, ours) = (opened.session, opened.page, o.session);
            return Err(failed("the host's answer", format!("session {s} page {p} for session {ours} page {claim:?}")));
        }
        let claimed = claim.is_some();
        let mut ch = Link::new(UnixStream::from(self.host.fds.remove(0)))?;
        let what = if claimed { "the host gave back the page it kept" } else { "the host opened the page" };
        crate::lx_event!("WEB_PANE_OPENED", what, session = o.session, page = opened.page, content_pid = opened.pid, claimed = claimed);
        let dh = Hello { range: DISPLAY_RANGE, role: None, version: None };
        ch.send(&dh.frame(display::kind::HELLO), &[])?;
        self.ch = Some(ch);
        self.page = Some(opened.page);
        // a page claimed back is where its content process has it
        if claimed {
            self.open.restore = (0, 0);
        }
        self.note_entry(self.open.restore);
        self.phase = Phase::DisplayHello;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_pane_the_brake_holds_at_the_third_loss_within_a_minute() {
        let t0 = Instant::now();
        let mut l = VecDeque::new();
        assert!(!brake(&mut l, t0));
        assert!(!brake(&mut l, t0 + Duration::from_secs(30)));
        // the first has left the window: two within it
        assert!(!brake(&mut l, t0 + Duration::from_secs(61)));
        assert!(brake(&mut l, t0 + Duration::from_secs(62)));
    }

    #[test]
    fn web_pane_a_version_1_host_is_spoken_to_and_keeps_nothing() {
        use super::super::frames::hello_answer;
        use super::super::task::HOST_RANGE;
        let answer = |min, cur| {
            let h = Hello { range: madcawl_wire::Range::new(min, cur), role: Some(host::role::DISPLAY), version: Some(cur) };
            hello_answer(&h.frame(host::kind::HELLO), host::kind::HELLO, HOST_RANGE)
        };
        assert_eq!(answer(1, 1), Ok(1), "a host from before claims is spoken to");
        assert!(answer(1, 1).is_ok_and(|v| v < host::KEEP_SINCE), "and keeps nothing");
        assert_eq!(answer(1, 2), Ok(host::KEEP_SINCE));
    }
}
