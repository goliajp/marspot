//! The `web-panes` file under the state root: for each open web pane,
//! its session id, the host's number for its page, where the page is
//! scrolled to and its address.  A core taking over from one that was
//! replaced reads it to claim each page back from the host, and opens
//! a page anew at its address and offset when the host no longer keeps
//! it.  Working state: rewritten in place, an entry gone when its pane
//! closes, at most one entry a web pane, the session cap.
//!
//! Entries change on the compositor thread (a page opened, scrolled or
//! gone somewhere else) and on the main thread (a pane restored or
//! closed); neither of those writes the file, a writer thread does.  A
//! pane registered, its page or address changed, or the pane closed is
//! written at once; a scroll once the entries have been still for
//! `QUIET`, or `MAX_LAG` after the first change not written, so a page
//! being scrolled costs no file write while it moves.  The main thread
//! writes what is pending when the shell pings the core, which it does
//! right before it replaces it, and stops all writing once the core's
//! loop has ended, so panes dropped on the way out keep their entries
//! for the core that comes next.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use super::hub::MAX_PANES;

pub const FILE: &str = "web-panes";
/// A scroll is written once the entries have not changed for this long…
pub const QUIET: Duration = Duration::from_secs(1);
/// …or this long after the first change not written down.
pub const MAX_LAG: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub session: u64,
    /// The host's number for the page, 0 before it opened
    pub page: u32,
    /// Where the page is scrolled to, CSS px
    pub scroll: (u32, u32),
    pub url: String,
}

#[derive(Default)]
struct Book {
    entries: Vec<Entry>,
    /// The first change not written down, and the last
    since: Option<Instant>,
    last: Option<Instant>,
    /// A change not written down is to be written at once
    urgent: bool,
    /// The core's loop has ended: nothing is written any more
    frozen: bool,
}

impl Book {
    const EMPTY: Book = Book { entries: Vec::new(), since: None, last: None, urgent: false, frozen: false };

    fn changed(&mut self, urgent: bool, now: Instant) {
        self.since.get_or_insert(now);
        self.last = Some(now);
        self.urgent |= urgent;
    }

    fn due(&self) -> Option<Instant> {
        let since = self.since.filter(|_| !self.frozen)?;
        match self.urgent {
            true => Some(since),
            false => Some((self.last? + QUIET).min(since + MAX_LAG)),
        }
    }

    /// The file's body, the changes taken as written; none when nothing
    /// is to be written.
    fn take(&mut self) -> Option<String> {
        if self.frozen || self.since.is_none() {
            return None;
        }
        (self.since, self.last, self.urgent) = (None, None, false);
        Some(render(&self.entries))
    }
}

static BOOK: Mutex<Book> = Mutex::new(Book::EMPTY);
static WAKE: Condvar = Condvar::new();
/// Held from taking the entries until the file is renamed in place, so
/// a write of older entries never lands after one of newer.
static WRITING: Mutex<()> = Mutex::new(());

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn path() -> PathBuf {
    marspot_term::paths::state_root().join(FILE)
}

/// Note a change, waking the writer, which starts with the first.
fn changed(mut b: MutexGuard<'static, Book>, urgent: bool) {
    b.changed(urgent, Instant::now());
    drop(b);
    static WRITER: Once = Once::new();
    WRITER.call_once(|| {
        let spawned = std::thread::Builder::new().name("web-panes-writer".into()).spawn(|| loop {
            wait_due();
            write_pending();
        });
        if let Err(e) = spawned {
            crate::lx_warn!("web_pane.registry_no_writer", &e.to_string());
        }
    });
    WAKE.notify_one();
}

/// Block until a write is due.
fn wait_due() {
    let mut b = lock(&BOOK);
    loop {
        let left = b.due().map(|t| t.saturating_duration_since(Instant::now()));
        b = match left {
            None => WAKE.wait(b).unwrap_or_else(|p| p.into_inner()),
            Some(left) if left.is_zero() => return,
            Some(left) => WAKE.wait_timeout(b, left).unwrap_or_else(|p| p.into_inner()).0,
        };
    }
}

/// Write the entries when a change is not written down yet.
fn write_pending() {
    let _w = lock(&WRITING);
    let Some(body) = lock(&BOOK).take() else { return };
    let path = path();
    let tmp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&tmp, body).and_then(|()| std::fs::rename(&tmp, &path)) {
        crate::lx_warn!("web_pane.registry_unwritten", &e.to_string());
    }
}

/// Write down at once what is not yet, on the caller's thread.
pub fn write_now() {
    write_pending();
}

/// The core's loop has ended: write down what is pending and nothing
/// after, so the panes the core drops on its way out keep their
/// entries for the core that comes next.
pub fn freeze() {
    write_pending();
    lock(&BOOK).frozen = true;
}

/// Whether `url` can be an entry's: one line of the file.
fn fits(url: &str) -> bool {
    url.len() <= madcawl_wire::input::MAX_URL && !url.contains(['\n', '\r'])
}

/// Set `e` in place of the entry of its session; an address that
/// cannot be written down leaves the entry's as it was.  A session past
/// the cap gets none.
pub fn set(e: Entry) {
    let mut b = lock(&BOOK);
    let at = b.entries.iter().position(|x| x.session == e.session);
    let url_ok = fits(&e.url);
    match at {
        Some(i) => {
            let old = &mut b.entries[i];
            let next = Entry { url: if url_ok { e.url } else { old.url.clone() }, ..e };
            if *old == next {
                return;
            }
            // only a scroll waits to be written
            let urgent = (old.page, &old.url) != (next.page, &next.url);
            *old = next;
            changed(b, urgent);
        }
        None if b.entries.len() < MAX_PANES && url_ok => {
            b.entries.push(e);
            changed(b, true);
        }
        None => {}
    }
}

/// Where session `session`'s page is scrolled to now.
pub fn scrolled(session: u64, scroll: (u32, u32)) {
    let mut b = lock(&BOOK);
    if let Some(e) = b.entries.iter_mut().find(|e| e.session == session && e.scroll != scroll) {
        e.scroll = scroll;
        changed(b, false);
    }
}

pub fn remove(session: u64) {
    let mut b = lock(&BOOK);
    let before = b.entries.len();
    b.entries.retain(|e| e.session != session);
    if b.entries.len() != before {
        changed(b, true);
    }
}

/// The file's lines: `session page x y url`.
pub fn render(entries: &[Entry]) -> String {
    let mut out = String::new();
    for e in entries {
        let _ = writeln!(out, "{} {} {} {} {}", e.session, e.page, e.scroll.0, e.scroll.1, e.url);
    }
    out
}

/// The entries in `text`; a line that does not read is passed over, and
/// no more than the cap are read.
pub fn parse(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for l in text.lines() {
        let mut f = l.splitn(5, ' ');
        let mut n = || f.next()?.parse::<u64>().ok();
        let (Some(session), Some(page), Some(x), Some(y)) = (n(), n(), n(), n()) else { continue };
        let (Ok(page), Ok(x), Ok(y), Some(url)) = (u32::try_from(page), u32::try_from(x), u32::try_from(y), f.next()) else {
            continue;
        };
        if session == 0 || url.is_empty() || !fits(url) || out.iter().any(|e| e.session == session) {
            continue;
        }
        out.push(Entry { session, page, scroll: (x, y), url: url.to_owned() });
        if out.len() == MAX_PANES {
            break;
        }
    }
    out
}

/// What the last core left, read without taking it.
pub fn read() -> Vec<Entry> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
