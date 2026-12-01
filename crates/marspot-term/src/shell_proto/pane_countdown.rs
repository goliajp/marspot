//! A countdown over a pane before marspot moves it to another account
//! unasked, shell ↔ core.
//!
//! The shell says `PaneCountdown` when the count starts (and again when
//! typing in the pane starts it over), and `PaneCountdownEnd` when it is
//! over, whichever way.  The core draws a card over the pane counting
//! the seconds down; `c` or a click on the card cancels, which the core
//! says with `CountdownCancel`.  Unlike a lock, a countdown drops no
//! input but that `c`.  The core answers each `PaneCountdown` with
//! `CountdownShown`, so the shell can tell a core that never drew it.
//!
//! A core that does not know these frames skips them; the shell then
//! moves the pane when the count would have ended, as before.

use std::io;

/// The longest text field carried; a longer one is cut at a character.
pub const COUNTDOWN_MAX_TEXT: usize = 32;

/// What the card counts down to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaneCountdown {
    /// When this count started, wall clock milliseconds: shell and core
    /// share the machine's clock.
    pub started_ms: u64,
    /// How many seconds it counts.
    pub secs: u8,
    /// The latest the move may be put off to by typing, wall clock
    /// milliseconds; a count started over never ends past it.
    pub latest_ms: u64,
    /// The rule's row that moves the pane (`A1`), which says why.
    pub row: String,
    /// The account it leaves, and the one it goes to (`P6`, `P9`).
    pub from: String,
    pub to: String,
}

/// Why the pane moves, as the card says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountdownReason {
    /// Its account is out or refused it.
    Out,
    LoggedOut,
    /// Its account will not last two hours.
    Short,
    /// The account allocation moves it.
    Moved,
}

impl PaneCountdown {
    /// When the count ends, wall clock milliseconds.
    pub fn ends_ms(&self) -> u64 {
        self.started_ms + self.secs as u64 * 1000
    }

    /// Why the pane moves, by the rule's row; a row a later build adds
    /// reads as the allocation's.
    pub fn reason(&self) -> CountdownReason {
        match self.row.as_str() {
            "A1" | "B1" | "C1" | "D1" => CountdownReason::Out,
            "A2" => CountdownReason::LoggedOut,
            "A4" => CountdownReason::Short,
            _ => CountdownReason::Moved,
        }
    }
}

/// How a countdown ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CountdownEnd {
    /// It ran out and the move goes ahead.
    Done = 0,
    /// The person cancelled it.
    Cancelled = 1,
    /// The shell took it back: the pane is locked, protected, or the
    /// move is no longer wanted.
    Withdrawn = 2,
}

/// How the person cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum CancelBy {
    Key = 0,
    Click = 1,
}

impl CancelBy {
    pub fn word(self) -> &'static str {
        match self {
            CancelBy::Key => "key",
            CancelBy::Click => "click",
        }
    }
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("pane countdown payload: {why}"))
}

fn put_text(v: &mut Vec<u8>, text: &str) {
    let mut end = text.len().min(COUNTDOWN_MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    v.push(end as u8);
    v.extend_from_slice(&text.as_bytes()[..end]);
}

fn take<'a>(p: &mut &'a [u8], n: usize) -> io::Result<&'a [u8]> {
    if p.len() < n {
        return Err(bad("too short"));
    }
    let (head, rest) = p.split_at(n);
    *p = rest;
    Ok(head)
}

fn u64_at(p: &mut &[u8]) -> io::Result<u64> {
    Ok(u64::from_le_bytes(take(p, 8)?.try_into().expect("eight bytes")))
}

fn text(p: &mut &[u8]) -> io::Result<String> {
    let len = take(p, 1)?[0] as usize;
    if len > COUNTDOWN_MAX_TEXT {
        return Err(bad("text over its cap"));
    }
    String::from_utf8(take(p, len)?.to_vec()).map_err(|_| bad("not utf-8"))
}

/// `sid u64, started_ms u64, latest_ms u64, secs u8`, then the texts
/// `row, from, to` (`len u8` + utf-8 each).  Bytes after that are a
/// later build's additions.
pub fn encode_pane_countdown(sid: u64, c: &PaneCountdown) -> Vec<u8> {
    let mut v = Vec::with_capacity(32);
    v.extend_from_slice(&sid.to_le_bytes());
    v.extend_from_slice(&c.started_ms.to_le_bytes());
    v.extend_from_slice(&c.latest_ms.to_le_bytes());
    v.push(c.secs);
    for t in [&c.row, &c.from, &c.to] {
        put_text(&mut v, t);
    }
    v
}

pub fn decode_pane_countdown(payload: &[u8]) -> io::Result<(u64, PaneCountdown)> {
    let mut p = payload;
    let sid = u64_at(&mut p)?;
    let started_ms = u64_at(&mut p)?;
    let latest_ms = u64_at(&mut p)?;
    let secs = take(&mut p, 1)?[0];
    let (row, from, to) = (text(&mut p)?, text(&mut p)?, text(&mut p)?);
    Ok((sid, PaneCountdown { started_ms, secs, latest_ms, row, from, to }))
}

/// `sid u64, end u8`.
pub fn encode_pane_countdown_end(sid: u64, end: CountdownEnd) -> Vec<u8> {
    let mut v = sid.to_le_bytes().to_vec();
    v.push(end as u8);
    v
}

pub fn decode_pane_countdown_end(payload: &[u8]) -> io::Result<(u64, CountdownEnd)> {
    let mut p = payload;
    let sid = u64_at(&mut p)?;
    let end = match take(&mut p, 1)?[0] {
        0 => CountdownEnd::Done,
        1 => CountdownEnd::Cancelled,
        // a later build's ending takes the card down all the same
        _ => CountdownEnd::Withdrawn,
    };
    Ok((sid, end))
}

/// `sid u64, by u8`.
pub fn encode_countdown_cancel(sid: u64, by: CancelBy) -> Vec<u8> {
    let mut v = sid.to_le_bytes().to_vec();
    v.push(by as u8);
    v
}

pub fn decode_countdown_cancel(payload: &[u8]) -> io::Result<(u64, CancelBy)> {
    let mut p = payload;
    let sid = u64_at(&mut p)?;
    let by = if take(&mut p, 1)?[0] == 1 { CancelBy::Click } else { CancelBy::Key };
    Ok((sid, by))
}

/// `sid u64, started_ms u64`: the count that started then is drawn.
pub fn encode_countdown_shown(sid: u64, started_ms: u64) -> Vec<u8> {
    let mut v = sid.to_le_bytes().to_vec();
    v.extend_from_slice(&started_ms.to_le_bytes());
    v
}

pub fn decode_countdown_shown(payload: &[u8]) -> io::Result<(u64, u64)> {
    let mut p = payload;
    Ok((u64_at(&mut p)?, u64_at(&mut p)?))
}

#[cfg(test)]
#[path = "pane_countdown_tests.rs"]
mod tests;
