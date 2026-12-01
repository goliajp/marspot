//! The compositor thread every web pane shares, started when the first
//! one opens.  It holds each pane's host connection, display channel,
//! compositor and textures, and blocks in `poll` on all their sockets,
//! the panes' wake pipes and its own, waking otherwise only at a
//! pane's deadline (a skipped frame to draw, textures to let go of), so
//! panes at rest cost nothing.  The main loop never waits on it: a pane
//! hands its opening over through `add` and reads what the thread
//! published from its `Shared`.

use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use objc2_metal::MTLDevice;

use super::gpu::Device;
use super::link::{drain, End};
use super::link_input::pipe;
use super::registry;
use super::task::{Gpu, Open, Task};

use super::{Note, Shared};

/// Web panes the thread serves at most, the session cap.
pub const MAX_PANES: usize = 64;

/// A pane handed to the thread.
pub(super) struct Arrival {
    pub(super) open: Open,
    pub(super) shared: Arc<Shared>,
    pub(super) wake: OwnedFd,
}

type Arrivals = Arc<Mutex<Vec<Arrival>>>;

struct Hub {
    arrivals: Arrivals,
    /// The write end of the thread's own wake pipe
    wake: OwnedFd,
}

static HUB: OnceLock<Result<Hub, String>> = OnceLock::new();

/// Hand `a` to the compositor thread, starting it on `device` first.
pub(super) fn add(a: Arrival, device: &Device) -> Result<(), String> {
    let hub = HUB.get_or_init(|| start(device.clone())).as_ref().map_err(Clone::clone)?;
    {
        let mut q = hub.arrivals.lock().unwrap_or_else(|p| p.into_inner());
        if q.len() >= MAX_PANES {
            return Err("too many web panes are opening".into());
        }
        q.push(a);
    }
    // the pipe does not block; a full one already wakes the thread
    // SAFETY: one byte from a live buffer to our own pipe
    unsafe { libc::write(hub.wake.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    Ok(())
}

/// Wake the thread, when it runs, to write the record down.
pub(super) fn poke() {
    if let Some(Ok(hub)) = HUB.get() {
        // SAFETY: one byte from a live buffer to our own pipe, which does not block
        unsafe { libc::write(hub.wake.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
    }
}

fn start(device: Device) -> Result<Hub, String> {
    let (read, write) = pipe().ok_or("no wake pipe")?;
    let queue = device.newCommandQueue().ok_or("Metal made no command queue")?;
    let gpu = Gpu { device, queue };
    let arrivals = Arrivals::default();
    let theirs = arrivals.clone();
    std::thread::Builder::new()
        .name("web-compositor".into())
        .spawn(move || run(read, gpu, &theirs))
        .map_err(|e| format!("no compositor thread: {e}"))?;
    Ok(Hub { arrivals, wake: write })
}

fn run(wake: OwnedFd, gpu: Gpu, arrivals: &Mutex<Vec<Arrival>>) {
    let mut tasks: Vec<Task> = Vec::new();
    let mut fds: Vec<libc::pollfd> = Vec::new();
    loop {
        let arrived = std::mem::take(&mut *arrivals.lock().unwrap_or_else(|p| p.into_inner()));
        for a in arrived {
            let shared = a.shared.clone();
            match tasks.len() < MAX_PANES {
                true => match Task::start(a.open, a.shared, a.wake) {
                    Ok(t) => tasks.push(t),
                    Err(e) => ended(&shared, e),
                },
                false => shared.set_note(Note::Failed("too many web panes".into())),
            }
        }
        fds.clear();
        fds.push(pollfd(wake.as_raw_fd()));
        fds.extend(tasks.iter().flat_map(|t| t.fds().map(pollfd)));
        let due = tasks.iter().filter_map(Task::deadline).chain(registry::due()).min();
        wait(&mut fds, due);
        if fds[0].revents != 0 {
            let _ = drain(wake.as_raw_fd());
        }
        let now = Instant::now();
        let mut i = 0;
        tasks.retain_mut(|t| {
            let r = &fds[1 + 3 * i..4 + 3 * i];
            i += 1;
            match t.step([r[0].revents != 0, r[1].revents != 0, r[2].revents != 0], &gpu, now) {
                Ok(()) => true,
                Err(e) => {
                    ended(&t.shared, e);
                    false
                }
            }
        });
        registry::flush_due(now);
    }
}

fn ended(shared: &Shared, e: End) {
    if let End::Failed(note) = e {
        crate::lx_warn!("web_pane.ended", &note.to_string());
        shared.set_note(note);
    }
}

fn pollfd(fd: i32) -> libc::pollfd {
    libc::pollfd { fd, events: libc::POLLIN, revents: 0 }
}

/// Block until a descriptor of `fds` is readable or hung up, or until
/// `deadline`.
fn wait(fds: &mut [libc::pollfd], deadline: Option<Instant>) {
    let ms = deadline.map_or(-1, |d| d.saturating_duration_since(Instant::now()).as_micros().div_ceil(1000).min(i32::MAX as u128) as i32);
    // SAFETY: `fds` is a live slice of pollfds for the call; an
    // interrupted poll returns early and the loop polls again
    unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
}
