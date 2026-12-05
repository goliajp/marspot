//! The compositor thread's side of a web pane's input: what the main
//! thread queued goes out on the display channel when the pane's wake
//! pipe is written (the latest size as a new list surface, then whether
//! the pane is shown, then the queue), and what the page says back waits
//! for the main thread.  Wheel movement scrolls the view here, at once;
//! the content process hears of it after (`scroll`).

use std::os::fd::{FromRawFd, OwnedFd};
use std::time::Instant;

use madcawl_wire::display::kind;
use madcawl_wire::input::{self, Scroll};
use madcawl_wire::Frame;

use super::frames::BAD_IN_A_ROW;
use super::input::Out;
use super::link::{failed, End, Link};
use super::task::Live;
use super::Shared;

/// What the thread is sending, between wakes.
pub(super) struct Sending {
    pub(super) session: u64,
    outs: Vec<Out>,
    /// Frames about input in a row that did not decode
    bad: u32,
}

impl Sending {
    pub(super) fn new(session: u64) -> Sending {
        Sending { session, outs: Vec::new(), bad: 0 }
    }

    /// Send what the main thread left: the latest size, whether the
    /// pane is shown, and the queue.
    pub(super) fn send(&mut self, ch: &mut Link, live: &mut Live, shared: &Shared, now: Instant) -> Result<(), End> {
        let (resize, visible) = {
            let mut g = shared.lock();
            self.outs.extend(g.out.drain(..));
            (g.resize.take(), g.visible.take())
        };
        if let Some((px, scale)) = resize
            && let Some((_, px)) = super::frames::page_size(px.0, px.1, scale)
        {
            live.resize(ch, px, scale)?;
        }
        if let Some(on) = visible {
            ch.send(&input::visible(on), &[])?;
            live.view.set_shown(on, now);
        }
        for o in self.outs.drain(..) {
            let f = match &o {
                Out::Scroll(dx, dy, at) => {
                    live.view.wheel(*dx, *dy, *at);
                    continue;
                }
                Out::Pointer(p) => p.frame(),
                Out::Key(k) => input::key(k.key.as_str(), k.text.as_str(), k.mods, k.repeat),
                Out::Copy(seq) => input::copy(*seq),
                Out::Paste(text) => input::paste(text),
            };
            ch.send(&f, &[])?;
        }
        scroll(ch, live)
    }

    /// A frame from the content process that is not a commit: the
    /// pointer's shape, copied text or a link to open, each for the main
    /// thread.  The page is untrusted: a frame that does not decode is
    /// passed over and counted, and `BAD_IN_A_ROW` of them end the
    /// channel, and with it the content process, as bad commits do.
    pub(super) fn page_said(&mut self, f: &Frame, shared: &Shared) -> Result<(), End> {
        if !matches!(f.kind, kind::CURSOR | kind::COPIED | kind::OPEN) {
            return Ok(());
        }
        let mut g = shared.lock();
        let ok = match f.kind {
            kind::CURSOR => input::cursor_of(f).map(|c| g.said.cursor = Some(c)),
            kind::COPIED => input::copied_of(f).map(|c| g.said.copied = Some(c)),
            _ => input::open_url(f).map(|u| g.said.open = Some(u)),
        };
        drop(g);
        match ok {
            Ok(()) => {
                self.bad = 0;
                (shared.notify)();
                Ok(())
            }
            Err(e) => {
                self.bad += 1;
                crate::lx_warn!("web_pane.bad_frame", &e.to_string(), session = self.session, in_a_row = self.bad);
                match self.bad >= BAD_IN_A_ROW {
                    true => Err(failed("the content process kept sending bad frames", e)),
                    false => Ok(()),
                }
            }
        }
    }
}

/// Tell the content process how far the view scrolled, when it may be
/// told: one scroll out at a time.
pub(super) fn scroll(ch: &mut Link, live: &mut Live) -> Result<(), End> {
    match live.view.scroll.take_send() {
        Some((dx, dy)) => ch.send(&Scroll { dx, dy }.frame(), &[]),
        None => Ok(()),
    }
}

/// A pipe whose ends do not block and are not inherited.
pub(super) fn pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    crate::spawn_gate::creating(|| {
        // SAFETY: room for two descriptors
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return None;
        }
        for fd in fds {
            // SAFETY: descriptors this process just made
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
            }
        }
        Some(())
    })?;
    // SAFETY: as above, owned from here on
    Some(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Shared {
        Shared { inner: std::sync::Mutex::new(Default::default()), notify: Box::new(|| {}) }
    }

    #[test]
    fn web_pane_bad_input_frames_three_in_a_row_end_the_channel() {
        let s = shared();
        let mut sending = Sending::new(1);
        let bad = Frame::new(kind::CURSOR);
        assert!(sending.page_said(&bad, &s).is_ok());
        assert!(sending.page_said(&bad, &s).is_ok());
        assert!(sending.page_said(&input::cursor(input::Cursor::Text), &s).is_ok(), "a good one starts the count again");
        assert!(sending.page_said(&bad, &s).is_ok());
        assert!(sending.page_said(&Frame::new(kind::COPIED), &s).is_ok());
        assert!(matches!(sending.page_said(&Frame::new(kind::OPEN), &s), Err(End::Failed(_))));
    }
}
