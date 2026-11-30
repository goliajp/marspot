//! One web pane on the compositor thread, from the first hello to the
//! page shown: it says hello to the host as the display end, opens the
//! page, says hello on the display channel it is handed, sends a list
//! surface and from then on takes each list commit that passes the
//! checks, draws it and scrolls it.  Nothing here blocks: each step
//! takes what its sockets already hold and returns.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use madcawl_wire::display::{self, released};
use madcawl_wire::host::{self, PaneOpen, PaneOpened};
use madcawl_wire::{Frame, Hello};

use super::frames::{hello_answer, Verdict, DISPLAY_RANGE};
use super::gpu::{Device, Queue};
use super::link::{drain, failed, End, Link};
use super::link_input::{scroll, Sending};
use super::lists::{attach, ListLive};
use super::view::View;
use super::{Note, Shared};

/// What a pane asks to open.
pub struct Open {
    pub socket: PathBuf,
    pub session: u64,
    pub url: String,
    /// The page, CSS px, and its view, device pixels
    pub css: (u32, u32),
    pub px: (u32, u32),
    pub scale: u32,
}

/// The GPU every pane on the thread draws with.
pub(super) struct Gpu {
    pub(super) device: Device,
    pub(super) queue: Queue,
}

/// A pane whose page is shown.  The view is dropped before the lists:
/// the compositor reads the atlases' memory until it lets go of them.
pub(super) struct Live {
    pub(super) view: View,
    pub(super) lists: ListLive,
    sending: Sending,
}

impl Live {
    /// A list surface for a view of `px` device pixels in place of the
    /// one before; what the old one held is not waited on.
    pub(super) fn resize(&mut self, ch: &mut Link, px: (u32, u32), scale: u32) -> Result<(), End> {
        let epoch = self.lists.commits.surface().epoch + 1;
        let lists = attach(ch, px, scale, epoch)?;
        self.view.unbind();
        self.lists = lists;
        self.view.bind(&self.lists, px, scale)
    }

    fn frame(&mut self, f: &Frame, ch: &mut Link, shared: &Shared) -> Result<(), End> {
        let session = self.sending.session;
        let c = match self.lists.judge(f) {
            Verdict::Take(c) => c,
            Verdict::Pass => return self.sending.page_said(f, shared),
            Verdict::Refused { why, close } => return refused(why, close, session),
        };
        let taken = self.view.set_list(self.lists.list(c.buffer as usize));
        // the content process answered: a scroll of ours waiting may go
        self.view.follow((c.scroll_x, c.scroll_y));
        scroll(ch, self)?;
        match taken {
            Ok(_) => match self.lists.commits.shown(&c) {
                Some(old) => ch.send(&released(old), &[]),
                None => Ok(()),
            },
            Err(e) => {
                ch.send(&released(c.seq), &[])?;
                crate::lx_warn!("web_pane.list_refused", &e.to_string(), session = session, seq = c.seq);
                match self.lists.commits.refuse("a list that failed the check") {
                    Verdict::Refused { why, close } => refused(why, close, session),
                    _ => Ok(()),
                }
            }
        }
    }
}

fn refused(why: &'static str, close: bool, session: u64) -> Result<(), End> {
    crate::lx_warn!("web_pane.commit_refused", why, session = session);
    match close {
        true => Err(failed("the content process kept sending bad commits", why)),
        false => Ok(()),
    }
}

enum Phase {
    HostHello,
    Opening,
    DisplayHello,
    Live(Box<Live>),
}

pub(super) struct Task {
    open: Open,
    pub(super) shared: Arc<Shared>,
    /// The read end of the pane's wake pipe; it hangs up when the pane closes
    wake: OwnedFd,
    host: Link,
    ch: Option<Link>,
    phase: Phase,
}

impl Task {
    pub(super) fn start(open: Open, shared: Arc<Shared>, wake: OwnedFd) -> Result<Task, End> {
        let s = UnixStream::connect(&open.socket).map_err(|e| failed("the madcawl host is not reachable", e))?;
        let mut host = Link::new(s)?;
        let hello = Hello { range: host::RANGE, role: Some(host::role::DISPLAY), version: None };
        host.send(&hello.frame(host::kind::HELLO), &[])?;
        Ok(Task { open, shared, wake, host, ch: None, phase: Phase::HostHello })
    }

    /// The host connection, the display channel (-1 before it comes)
    /// and the wake pipe.
    pub(super) fn fds(&self) -> [RawFd; 3] {
        [self.host.fd(), self.ch.as_ref().map_or(-1, Link::fd), self.wake.as_raw_fd()]
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        match &self.phase {
            Phase::Live(l) => l.view.deadline(),
            _ => None,
        }
    }

    /// Take what the sockets in `ready` hold, then draw what is new.
    pub(super) fn step(&mut self, ready: [bool; 3], gpu: &Gpu, now: Instant) -> Result<(), End> {
        let [from_host, from_ch, woken] = ready;
        if woken {
            drain(self.wake.as_raw_fd())?;
        }
        if from_host {
            self.host.fill()?;
        }
        if from_ch && let Some(ch) = &mut self.ch {
            ch.fill()?;
        }
        let was_live = matches!(self.phase, Phase::Live(_));
        self.handshake(gpu)?;
        let (Phase::Live(live), Some(ch)) = (&mut self.phase, &mut self.ch) else { return Ok(()) };
        // what the pane left before its page was shown goes out now
        let woken = woken || !was_live;
        while let Some(f) = ch.ready()? {
            live.frame(&f, ch, &self.shared)?;
        }
        // nothing the host says is acted on yet; reading keeps a hang-up
        // from going unseen
        while self.host.ready()?.is_some() {}
        self.host.fds.clear();
        if woken {
            let mut sending = std::mem::replace(&mut live.sending, Sending::new(0));
            let sent = sending.send(ch, live, &self.shared, now);
            live.sending = sending;
            sent?;
        }
        live.view.tick(now, &self.shared);
        live.view.draw(&gpu.device, &self.shared, self.open.session)
    }

    fn handshake(&mut self, gpu: &Gpu) -> Result<(), End> {
        let o = &self.open;
        loop {
            match self.phase {
                Phase::Live(_) => return Ok(()),
                Phase::HostHello => {
                    let Some(f) = self.host.ready()? else { return Ok(()) };
                    hello_answer(&f, host::kind::HELLO, host::RANGE).map_err(|u| End::Failed(Note::Unspoken("host", host::RANGE, u)))?;
                    let open = PaneOpen { session: o.session, url: o.url.clone(), width: o.css.0, height: o.css.1, scale: o.scale };
                    self.host.send(&open.frame(), &[])?;
                    self.phase = Phase::Opening;
                }
                Phase::Opening => {
                    let Some(f) = self.host.ready()? else { return Ok(()) };
                    let opened = PaneOpened::from_frame(&f).map_err(|e| {
                        let why = host::refusal(&f).map_or_else(|| e.to_string(), |(code, text)| format!("{text} ({code})"));
                        failed("the host did not open the page", why)
                    })?;
                    if self.host.fds.len() != 1 {
                        return Err(failed("the host's answer", "no display channel came with it"));
                    }
                    let mut ch = Link::new(UnixStream::from(self.host.fds.remove(0)))?;
                    crate::lx_event!("WEB_PANE_OPENED", "the host opened the page", session = o.session, page = opened.page, content_pid = opened.pid);
                    let dh = Hello { range: DISPLAY_RANGE, role: None, version: None };
                    ch.send(&dh.frame(display::kind::HELLO), &[])?;
                    self.ch = Some(ch);
                    self.phase = Phase::DisplayHello;
                }
                Phase::DisplayHello => {
                    let ch = self.ch.as_mut().expect("the display channel came before this phase");
                    let Some(f) = ch.ready()? else { return Ok(()) };
                    hello_answer(&f, display::kind::HELLO, DISPLAY_RANGE)
                        .map_err(|u| End::Failed(Note::Unspoken("content process", DISPLAY_RANGE, u)))?;
                    let lists = attach(ch, o.px, o.scale, 1)?;
                    let mut view = View::new(&gpu.device, &gpu.queue, o.px, o.scale)?;
                    view.bind(&lists, o.px, o.scale)?;
                    self.phase = Phase::Live(Box::new(Live { view, lists, sending: Sending::new(o.session) }));
                }
            }
        }
    }
}
