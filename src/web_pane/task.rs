//! One web pane on the compositor thread, from the first hello to the
//! page shown: it says hello to the host as the display end, claims the
//! page the host kept for it or opens it, says hello on the display
//! channel it is handed, sends a list surface and from then on takes
//! each list commit that passes the checks, draws it and scrolls it.
//! When the page is lost, or the host is, it opens it again
//! (`task_life`).  Nothing here blocks: each step takes what its sockets
//! already hold and returns.

use std::collections::VecDeque;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use madcawl_wire::display::{self, released};
use madcawl_wire::host::{self, PaneClaim, PaneOpen, PaneOpened};
use madcawl_wire::{tag, Frame, Hello};

use super::frames::{hello_answer, Verdict, DISPLAY_RANGE};
use super::gpu::{Device, Queue};
use super::link::{drain, failed, End, Link};
use super::link_input::{scroll, Sending};
use super::lists::{attach, ListLive};
use super::registry::{self, Entry};
use super::scroll::Scroll;
use super::view::View;
use super::{Note, Shared};

/// The host connection versions this build speaks: from the one that
/// keeps pages across a restart of the display end.
pub const HOST_RANGE: madcawl_wire::Range = madcawl_wire::Range::new(host::KEEP_SINCE, host::KEEP_SINCE);

/// What a pane asks to open.
pub struct Open {
    pub socket: PathBuf,
    pub session: u64,
    pub url: String,
    /// The page, CSS px, and its view, device pixels
    pub css: (u32, u32),
    pub px: (u32, u32),
    pub scale: u32,
    /// The page the host kept for this pane, claimed before opening it anew
    pub claim: Option<u32>,
    /// Where to scroll the page once it is shown, CSS px
    pub restore: (u32, u32),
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
    /// The view's size, device pixels, and its scale
    pub(super) px: (u32, u32),
    pub(super) scale: u32,
    /// Where to scroll a page opened again, once its first list is shown
    restore: Option<(u32, u32)>,
    /// The page's address, when a commit said it moved
    pub(super) url: Option<String>,
}

impl Live {
    /// A list surface for a view of `px` device pixels in place of the
    /// one before; what the old one held is not waited on.
    pub(super) fn resize(&mut self, ch: &mut Link, px: (u32, u32), scale: u32) -> Result<(), End> {
        let epoch = self.lists.commits.surface().epoch + 1;
        let lists = attach(ch, px, scale, epoch)?;
        self.view.unbind();
        self.lists = lists;
        (self.px, self.scale) = (px, scale);
        self.view.bind(&self.lists, px, scale)
    }

    fn frame(&mut self, f: &Frame, ch: &mut Link, shared: &Shared) -> Result<(), End> {
        let session = self.sending.session;
        let c = match self.lists.judge(f) {
            Verdict::Take(c) => c,
            Verdict::Pass => return self.sending.page_said(f, shared),
            Verdict::Refused { why, close } => return refused(why, close, session),
        };
        if let Some(u) = f.get_str(tag::URL) {
            self.url = Some(u.to_owned());
        }
        let taken = self.view.set_list(self.lists.list(c.buffer as usize));
        // the content process answered: a scroll of ours waiting may go
        self.view.follow((c.scroll_x, c.scroll_y));
        if taken.is_ok()
            && let Some((x, y)) = self.restore.take()
        {
            let h = |v: u32| i32::try_from(u64::from(v) * 100).unwrap_or(i32::MAX);
            self.view.wheel(h(x), h(y), Instant::now());
        }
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

pub(super) enum Phase {
    HostHello,
    /// A claim or an open is out; `claiming` while it is a claim
    Opening { claiming: bool },
    DisplayHello,
    Live(Box<Live>),
}

pub(super) struct Task {
    pub(super) open: Open,
    pub(super) shared: Arc<Shared>,
    /// The read end of the pane's wake pipe; it hangs up when the pane closes
    wake: OwnedFd,
    pub(super) host: Link,
    pub(super) ch: Option<Link>,
    pub(super) phase: Phase,
    /// The host's number for the page shown, once opened
    pub(super) page: Option<u32>,
    /// The view of a page that was lost, drawn into again for the next
    pub(super) kept: Option<View>,
    /// When pages of this pane were lost, the last minute's
    pub(super) losses: VecDeque<Instant>,
}

/// A host connection past the hello sent.
pub(super) fn connect(socket: &std::path::Path) -> Result<Link, End> {
    let s = UnixStream::connect(socket).map_err(|e| failed("the madcawl host is not reachable", e))?;
    let mut host = Link::new(s)?;
    let hello = Hello { range: HOST_RANGE, role: Some(host::role::DISPLAY), version: None };
    host.send(&hello.frame(host::kind::HELLO), &[])?;
    Ok(host)
}

impl Task {
    pub(super) fn start(open: Open, shared: Arc<Shared>, wake: OwnedFd) -> Result<Task, End> {
        // written down before anything can fail: a pane in a saved
        // layout without a record would come back as a terminal
        let (session, page, scroll, url) = (open.session, open.claim.unwrap_or(0), open.restore, open.url.clone());
        registry::set(Entry { session, page, scroll, url });
        let host = connect(&open.socket)?;
        let (ch, phase, page, kept, losses) = (None, Phase::HostHello, None, None, VecDeque::new());
        Ok(Task { open, shared, wake, host, ch, phase, page, kept, losses })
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
        if woken && let Err(e) = drain(self.wake.as_raw_fd()) {
            return Err(self.closed(e));
        }
        if from_host && let Err(e) = self.host.fill() {
            return self.host_gone(e, now);
        }
        if from_ch
            && let Some(ch) = &mut self.ch
            && let Err(e) = ch.fill()
        {
            return self.lose(&super::link::why(&e), now);
        }
        let was_live = matches!(self.phase, Phase::Live(_));
        self.handshake(gpu)?;
        if let Some(why) = self.host_said()? {
            return self.lose(&why, now);
        }
        let (Phase::Live(live), Some(ch)) = (&mut self.phase, &mut self.ch) else { return Ok(()) };
        // what the pane left before its page was shown goes out now
        let woken = woken || !was_live;
        while let Some(f) = ch.ready()? {
            live.frame(&f, ch, &self.shared)?;
        }
        if let Some(u) = live.url.take() {
            self.open.url = u;
            let (session, page) = (self.open.session, self.page.unwrap_or(0));
            registry::set(Entry { session, page, scroll: live.view.scroll.css(), url: self.open.url.clone() });
        }
        if woken {
            let mut sending = std::mem::replace(&mut live.sending, Sending::new(0));
            let sent = sending.send(ch, live, &self.shared, now);
            live.sending = sending;
            sent?;
        }
        registry::scrolled(self.open.session, live.view.scroll.css());
        live.view.tick(now, &self.shared);
        live.view.draw(&gpu.device, &self.shared, self.open.session)
    }

    /// Write down where the page is, for a core that takes over.
    pub(super) fn note_entry(&self, scroll: (u32, u32)) {
        let e = Entry { session: self.open.session, page: self.page.unwrap_or(0), scroll, url: self.open.url.clone() };
        registry::set(e);
    }

    fn handshake(&mut self, gpu: &Gpu) -> Result<(), End> {
        loop {
            match self.phase {
                Phase::Live(_) => return Ok(()),
                Phase::HostHello => {
                    let Some(f) = self.host.ready()? else { return Ok(()) };
                    hello_answer(&f, host::kind::HELLO, HOST_RANGE).map_err(|u| End::Failed(Note::Unspoken("host", HOST_RANGE, u)))?;
                    let claim = self.open.claim.take();
                    let f = match claim {
                        Some(page) => PaneClaim { session: self.open.session, page }.frame(),
                        None => self.open_frame(),
                    };
                    self.host.send(&f, &[])?;
                    self.phase = Phase::Opening { claiming: claim.is_some() };
                }
                Phase::Opening { claiming } => {
                    let Some(f) = self.host.ready()? else { return Ok(()) };
                    // a page lost before this one opened is passed over
                    if f.kind == host::kind::PANE_LOST {
                        continue;
                    }
                    let Ok(opened) = PaneOpened::from_frame(&f) else {
                        let why = host::refusal(&f).map_or_else(|| format!("a frame of kind {}", f.kind), |(code, text)| format!("{text} ({code})"));
                        if claiming {
                            // the host no longer keeps it: open it anew where it was
                            crate::lx_info!("web_pane.claim_refused", &why, session = self.open.session);
                            self.host.send(&self.open_frame(), &[])?;
                            self.phase = Phase::Opening { claiming: false };
                            continue;
                        }
                        return Err(failed("the host did not open the page", why));
                    };
                    self.opened(opened, claiming)?;
                }
                Phase::DisplayHello => {
                    let ch = self.ch.as_mut().expect("the display channel came before this phase");
                    let Some(f) = ch.ready()? else { return Ok(()) };
                    hello_answer(&f, display::kind::HELLO, DISPLAY_RANGE)
                        .map_err(|u| End::Failed(Note::Unspoken("content process", DISPLAY_RANGE, u)))?;
                    let o = &self.open;
                    let lists = attach(ch, o.px, o.scale, 1)?;
                    let mut view = match self.kept.take() {
                        Some(mut v) => {
                            v.scroll = Scroll::new(o.scale);
                            v
                        }
                        None => View::new(&gpu.device, &gpu.queue, o.px, o.scale)?,
                    };
                    view.bind(&lists, o.px, o.scale)?;
                    if !view.shown() {
                        ch.send(&madcawl_wire::input::visible(false), &[])?;
                    }
                    let restore = (o.restore != (0, 0)).then_some(o.restore);
                    let sending = Sending::new(o.session);
                    let live = Live { view, lists, sending, px: o.px, scale: o.scale, restore, url: None };
                    self.phase = Phase::Live(Box::new(live));
                }
            }
        }
    }

    /// The `PANE_OPEN` for this pane's page, at its address, size and
    /// offset now.
    pub(super) fn open_frame(&self) -> Frame {
        let o = &self.open;
        PaneOpen { session: o.session, url: o.url.clone(), width: o.css.0, height: o.css.1, scale: o.scale }.frame()
    }

    fn opened(&mut self, opened: PaneOpened, claimed: bool) -> Result<(), End> {
        if self.host.fds.len() != 1 {
            return Err(failed("the host's answer", "no display channel came with it"));
        }
        let mut ch = Link::new(UnixStream::from(self.host.fds.remove(0)))?;
        let o = &self.open;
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
