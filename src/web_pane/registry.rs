//! The `web-panes` file under the state root: for each open web pane,
//! its session id, the host's number for its page, where the page is
//! scrolled to and its address.  A core taking over from one that was
//! replaced reads it to claim each page back from the host, and opens
//! a page anew at its address and offset when the host no longer keeps
//! it.  Working state: rewritten in place, an entry gone when its pane
//! closes, at most one entry a web pane, the session cap.
//!
//! Entries change on the compositor thread (a page opened, scrolled or
//! gone somewhere else) and on the main thread (a pane closed); the
//! compositor thread writes the file once the entries have been still
//! for `QUIET`, or `MAX_LAG` after the first change not written, so a
//! page being scrolled costs no file write while it moves.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::hub::MAX_PANES;

pub const FILE: &str = "web-panes";
/// The file is written once the entries have not changed for this long…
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
}

impl Book {
    fn changed(&mut self) {
        let now = Instant::now();
        self.since.get_or_insert(now);
        self.last = Some(now);
    }

    fn due(&self) -> Option<Instant> {
        Some((self.last? + QUIET).min(self.since? + MAX_LAG))
    }
}

static BOOK: Mutex<Book> = Mutex::new(Book { entries: Vec::new(), since: None, last: None });

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(|p| p.into_inner())
}

fn path() -> PathBuf {
    marspot_term::paths::state_root().join(FILE)
}

/// Whether `url` can be an entry's: one line of the file.
fn fits(url: &str) -> bool {
    url.len() <= madcawl_wire::input::MAX_URL && !url.contains(['\n', '\r'])
}

/// Set `e` in place of the entry of its session; an address that
/// cannot be written down leaves the entry's as it was.  A session past
/// the cap gets none.
pub fn set(e: Entry) {
    let mut b = book();
    let at = b.entries.iter().position(|x| x.session == e.session);
    let url_ok = fits(&e.url);
    match at {
        Some(i) => {
            let old = &mut b.entries[i];
            let next = Entry { url: if url_ok { e.url } else { old.url.clone() }, ..e };
            if *old == next {
                return;
            }
            *old = next;
        }
        None if b.entries.len() < MAX_PANES && url_ok => b.entries.push(e),
        None => return,
    }
    b.changed();
}

/// Where session `session`'s page is scrolled to now.
pub fn scrolled(session: u64, scroll: (u32, u32)) {
    let mut b = book();
    if let Some(e) = b.entries.iter_mut().find(|e| e.session == session && e.scroll != scroll) {
        e.scroll = scroll;
        b.changed();
    }
}

pub fn remove(session: u64) {
    let mut b = book();
    let before = b.entries.len();
    b.entries.retain(|e| e.session != session);
    if b.entries.len() != before {
        b.changed();
    }
}

/// When the file is next due to be written, if it is.
pub fn due() -> Option<Instant> {
    book().due()
}

/// Write the file if it is due at `now`.
pub fn flush_due(now: Instant) {
    let body = {
        let mut b = book();
        if b.due().is_none_or(|t| t > now) {
            return;
        }
        (b.since, b.last) = (None, None);
        render(&b.entries)
    };
    write(&body);
}

fn write(body: &str) {
    let path = path();
    let tmp = path.with_extension("tmp");
    if let Err(e) = std::fs::write(&tmp, body).and_then(|()| std::fs::rename(&tmp, &path)) {
        crate::lx_warn!("web_pane.registry_unwritten", &e.to_string());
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

/// At a core's start: the entries the last core left, of which the
/// panes `keep` says are restored stay; the file is rewritten at once
/// when any go.
pub fn load(keep: impl Fn(&Entry) -> bool) -> Vec<Entry> {
    let all = std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default();
    let kept: Vec<Entry> = all.iter().filter(|e| keep(e)).cloned().collect();
    if kept.len() != all.len() {
        write(&render(&kept));
    }
    book().entries.clone_from(&kept);
    kept
}

/// What the last core left, read without taking it.
pub fn read() -> Vec<Entry> {
    std::fs::read_to_string(path()).map(|t| parse(&t)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_pane_registry_lines_round_trip_and_bad_ones_are_passed_over() {
        let a = Entry { session: 7, page: 3, scroll: (0, 1600), url: "file:///a b.html".into() };
        let b = Entry { session: 9, page: 0, scroll: (12, 0), url: "https://x.test/?q=1 2".into() };
        let text = render(&[a.clone(), b.clone()]);
        assert_eq!(parse(&text), vec![a.clone(), b]);
        let junk = "\nx 1 2 3 u\n0 1 2 3 u\n7 1 2 3\n8 99999999999 0 0 u\n7 5 5 5 dup\n";
        assert_eq!(parse(&format!("{text}{junk}")).len(), 2, "bad lines and a second entry of a session are passed over");
    }

    #[test]
    fn web_pane_registry_is_written_once_still_or_at_the_lag() {
        let t = Instant::now();
        let s = Duration::from_secs;
        let b = |since, last| Book { entries: Vec::new(), since: Some(t + s(since)), last: Some(t + s(last)) };
        assert_eq!(b(0, 10).due(), Some(t + s(11)), "a second after the last change");
        assert_eq!(b(0, 40).due(), Some(t + MAX_LAG), "changing for longer than the lag");
        assert_eq!(Book::default().due(), None);
    }

    #[test]
    fn web_pane_registry_reads_no_more_than_the_cap() {
        let many: Vec<Entry> = (1..=MAX_PANES as u64 + 5).map(|s| Entry { session: s, page: 1, scroll: (0, 0), url: "u".into() }).collect();
        assert_eq!(parse(&render(&many)).len(), MAX_PANES);
    }

    #[test]
    fn web_pane_registry_keeps_an_address_that_cannot_be_written_down_out() {
        assert!(fits("file:///a.html") && !fits("a\nb") && !fits(&"x".repeat(madcawl_wire::input::MAX_URL + 1)));
    }
}
