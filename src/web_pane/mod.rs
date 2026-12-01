//! A web pane: a page that madcawl's host opens in a content process of
//! its own, which writes the page's display lists into shared memory;
//! the compositor thread all web panes share (`hub`) draws them into
//! textures shown in the panes' places.  The pane on the main thread
//! holds a small grid for what it has to say (opening, a version that
//! does not match, a failure) and the latest texture the thread
//! published; the thread does all the talking and all the drawing.

mod frames;
mod dev;
pub mod dev_script;
pub mod gpu;
mod hub;
pub mod input;
mod link;
mod link_input;
mod note;
mod resume;
mod lists;
mod scroll;
pub mod registry;
mod task;
mod task_life;
mod view;

use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use madcawl_wire::Range;

use crate::grid::Grid;
pub use dev::{dev_host_program, dev_url, entry_points};
pub use frames::Unspoken;
use gpu::{Device, Texture};

/// The socket the shell binds for madcawl's host, under the state root.
pub const HOST_SOCKET: &str = "madcawl.sock";

/// What the pane says in place of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Opening,
    Shown,
    /// Which side, our range, and how the ranges failed to meet
    Unspoken(&'static str, Range, Unspoken),
    Failed(String),
    /// The page was lost and is being opened again, and why; the last
    /// picture stays under this
    Lost(String),
}

/// A picture to draw: the texture and its size in device pixels.
pub struct Image<'a> {
    pub texture: &'a Texture,
    pub width: u32,
    pub height: u32,
}

/// A picture a frame showed: its number, its size in device pixels and
/// where it is scrolled to, CSS px.
#[derive(Clone, Copy, Debug, Default)]
pub struct Drawn {
    pub seq: u64,
    pub size: (u32, u32),
    pub scrolled: (u32, u32),
}

#[derive(Clone)]
struct Shown {
    seq: u64,
    texture: Texture,
    size: (u32, u32),
    /// Where the view of the page is scrolled to, CSS px
    scrolled: (u32, u32),
}

#[derive(Default)]
struct Inner {
    note: Option<Note>,
    shown: Option<Shown>,
    /// The newest picture a finished frame showed.
    drawn: u64,
    out: std::collections::VecDeque<input::Out>,
    /// Whether the pane is shown and its size (device pixels, scale),
    /// the latest of each not yet sent
    visible: Option<bool>,
    resize: Option<((f64, f64), u32)>,
    said: input::Said,
}

/// What the connection thread and the pane share.
pub struct Shared {
    inner: Mutex<Inner>,
    notify: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn set_note(&self, note: Note) {
        self.lock().note = Some(note);
        (self.notify)();
    }

    fn show(&self, seq: u64, texture: Texture, size: (u32, u32), scrolled: (u32, u32)) {
        {
            let mut g = self.lock();
            g.shown = Some(Shown { seq, texture, size, scrolled });
            g.note = Some(Note::Shown);
        }
        (self.notify)();
    }

    /// The textures were let go of: nothing to show until the next.
    fn unshow(&self) {
        self.lock().shown = None;
        (self.notify)();
    }

    fn drawn(&self) -> u64 {
        self.lock().drawn
    }
}

/// Where and how a pane's page is opened.
pub struct Opening {
    pub url: String,
    /// The pane, device pixels
    pub px: (f64, f64),
    /// Device pixels per CSS px, in hundredths
    pub scale: u32,
}

pub struct WebPane {
    id: u64,
    grid: Grid,
    note: Note,
    url: String,
    shared: Arc<Shared>,
    /// The write end of the pane's wake pipe; dropping it ends the
    /// pane's part of the compositor thread, and with it the page.
    wake: Option<OwnedFd>,
    /// The picture last taken from the thread.
    current: Option<Shown>,
    /// The picture a frame showed that has not finished yet, and the
    /// last one the thread was told of.
    in_flight: Drawn,
    told: u64,
    /// Larger each time the grid or the picture changes.
    rev: u64,
    visible: bool,
    /// The pane's size in device pixels and its scale, once opened
    px: Option<((f64, f64), u32)>,
    /// The page took a press that has not been let go of
    pub pressed: bool,
    /// The pointer is over the page
    pub hovered: bool,
    /// The copy last asked for and not yet answered, by number
    copy_seq: u64,
    awaiting_copy: Option<u64>,
    stray_copies: u64,
    /// A press with Command held lets one link open in a pane of its own
    open_allowed: bool,
    /// A page the host kept for this pane across a core's restart, and
    /// where it was scrolled to, until the pane is opened
    resume: Option<(u32, (u32, u32))>,
}

impl WebPane {
    /// A pane for `url` that has not opened it yet; `notify` is called
    /// on the connection thread whenever there is something new to draw.
    pub fn new(id: u64, url: String, cols: u16, rows: u16, notify: Box<dyn Fn() + Send + Sync>) -> WebPane {
        let shared = Arc::new(Shared { inner: Mutex::new(Inner::default()), notify });
        let mut p = WebPane {
            id,
            grid: Grid::new(cols.max(20), rows.max(3)),
            note: Note::Opening,
            url,
            shared,
            wake: None,
            current: None,
            in_flight: Drawn::default(),
            told: 0,
            rev: 0,
            visible: true,
            px: None,
            pressed: false,
            hovered: false,
            copy_seq: 0,
            awaiting_copy: None,
            stray_copies: 0,
            open_allowed: false,
            resume: None,
        };
        p.paint();
        p
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn note(&self) -> &Note {
        &self.note
    }

    /// Hand the pane, `o.px` device pixels, to the compositor thread.
    pub fn open(&mut self, socket: PathBuf, o: Opening, device: Device) {
        if self.wake.is_some() {
            return;
        }
        let (claim, restore) = match self.resume.take() {
            Some((page, scroll)) => ((page != 0).then_some(page), scroll),
            None => (None, (0, 0)),
        };
        let Some((css, px)) = frames::page_size(o.px.0, o.px.1, o.scale) else {
            return self.say(Note::Failed(format!("the pane is too small: {:?}", o.px)));
        };
        let Some((read, write)) = link_input::pipe() else {
            return self.say(Note::Failed("no wake pipe".into()));
        };
        self.px = Some((o.px, o.scale));
        let open = task::Open { socket, session: self.id, url: o.url, css, px, scale: o.scale, claim, restore };
        let arrival = hub::Arrival { open, shared: self.shared.clone(), wake: read };
        match hub::add(arrival, &device) {
            Ok(()) => self.wake = Some(write),
            Err(e) => self.say(Note::Failed(e)),
        }
    }

    fn say(&mut self, note: Note) {
        self.note = note;
        self.paint();
    }

    /// Take what the thread published; whether the pane looks different.
    pub fn refresh(&mut self) -> bool {
        let (note, shown) = {
            let g = self.shared.lock();
            (g.note.clone(), g.shown.clone())
        };
        let mut changed = false;
        if let Some(note) = note.filter(|n| *n != self.note) {
            self.say(note);
            changed = true;
        }
        if shown.as_ref().map(|s| s.seq) != self.current.as_ref().map(|c| c.seq) {
            self.current = shown;
            self.rev += 1;
            changed = true;
        }
        changed
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// The picture a frame being built draws, noted as the one it shows.
    pub fn image(&mut self) -> Option<Image<'_>> {
        let c = self.current.as_ref()?;
        self.in_flight = Drawn { seq: c.seq, size: c.size, scrolled: c.scrolled };
        Some(Image { texture: &c.texture, width: c.size.0, height: c.size.1 })
    }

    /// The frame that drew `image` has finished: the thread may draw
    /// into the texture it showed before.  The picture it showed, when
    /// the thread had not heard of it.
    pub fn frame_finished(&mut self) -> Option<Drawn> {
        if self.in_flight.seq <= self.told {
            return None;
        }
        self.told = self.in_flight.seq;
        self.shared.lock().drawn = self.told;
        self.wake();
        Some(self.in_flight)
    }

    fn wake(&self) {
        if let Some(w) = &self.wake {
            // the pipe does not block; a full one already wakes the thread
            // SAFETY: one byte from a live buffer to our own pipe
            unsafe { libc::write(std::os::fd::AsRawFd::as_raw_fd(w), [1u8].as_ptr().cast(), 1) };
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.grid = Grid::new(cols.max(20), rows.max(3));
        self.paint();
    }
}
