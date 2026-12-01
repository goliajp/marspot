//! A pane marspot itself is driving, shell → core.
//!
//! While a sequence marspot runs owns a pane (a restore after the
//! machine restarted, an account switch, a Codex refresh, a kept pane
//! reopened, a helper started), the shell says `PaneBusy`; the core
//! then drops every key, paste, drop and pointer report for that pane
//! and draws a card over it saying what is happening.  `PaneFree` ends
//! it, with what failed when something did.
//!
//! The shell says the words as codes and the core picks the sentence in
//! the interface language; names, models, directories and ids are not
//! translated and travel as text.  A core that does not know these
//! frames skips them: the pane is then not locked, and nothing breaks.
//!
//! The lock is never left behind: `started_ms + bound_ms` is when the
//! core lets go on its own, whatever the shell said or failed to say.

use std::io;

/// The longest text field carried; a longer one is cut at a character.
pub const BUSY_MAX_TEXT: usize = 256;
/// The most steps a card lists.
pub const BUSY_MAX_STEPS: usize = 8;

/// What the sequence is doing, the card's first line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BusyVerb {
    Working = 0,
    Restoring = 1,
    SwitchingAccount = 2,
    RefreshingCodex = 3,
    ReopeningKept = 4,
    StartingHelper = 5,
    QuittingCodex = 6,
    Resuming = 7,
}

/// Why it runs, the card's third line; `a` and `b` are its values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BusyWhy {
    None = 0,
    MachineRestarted = 1,
    /// Account `a` ran out; moving to `b`.
    AccountOut = 2,
    /// Moving to account `b` because someone asked for it.
    AccountAsked = 3,
    KeptGone = 4,
    /// Codex `a` → `b`.
    CodexUpdate = 5,
    /// Resting long enough to be put away.
    Idle = 6,
    /// Asked for by pane `a`.
    HelperAsked = 7,
    /// The account allocation moved it from `a` to `b`.
    AccountMoved = 8,
}

/// One step a card lists; `arg` is its value where it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BusyStepKind {
    /// The text in `arg` as it is.
    Label = 0,
    /// Start the shell in directory `arg`.
    StartShell = 1,
    ApplyLaunchArgs = 2,
    /// Resume conversation `arg`.
    ResumeConversation = 3,
    NoticeSent = 4,
    /// Quit agent `arg`.
    QuitAgent = 5,
    /// Start on account `arg`.
    StartOn = 6,
    WaitIdle = 7,
    /// Start agent `arg`.
    StartAgent = 8,
    FirstScreen = 9,
    HandTask = 10,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BusyStep {
    pub kind: BusyStepKind,
    pub arg: String,
}

/// Everything the card says.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaneBusy {
    pub verb: BusyVerb,
    pub why: BusyWhy,
    pub why_a: String,
    pub why_b: String,
    pub agent: String,
    /// Short label (`fable5.2`), not the full id.
    pub model: String,
    /// The project directory, unshortened; the core shortens it.
    pub dir: String,
    pub steps: Vec<BusyStep>,
    /// The step running now; `steps.len()` once all are done.
    pub current: u8,
    /// Wall clock, milliseconds since the epoch: shell and core share
    /// the machine's clock, and a value that does not move lets the
    /// shell give the same frame again to a core that just came up.
    pub started_ms: u64,
    pub bound_ms: u32,
}

/// How a sequence ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum BusyEnd {
    Done = 0,
    TimedOut = 1,
    Failed = 2,
    Cancelled = 3,
    /// Ran past its whole bound.
    OverBound = 4,
}

/// `PaneFree`: the lock is off; `step` and `detail` say where and why
/// when `end` is not `Done`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PaneFree {
    pub end: BusyEnd,
    pub step: u8,
    pub detail: String,
}

impl BusyVerb {
    fn from_u8(v: u8) -> Self {
        use BusyVerb::*;
        [Working, Restoring, SwitchingAccount, RefreshingCodex, ReopeningKept, StartingHelper, QuittingCodex, Resuming]
            .get(v as usize)
            .copied()
            // a later build's verb reads as the plain one
            .unwrap_or(Working)
    }
}

impl BusyWhy {
    fn from_u8(v: u8) -> Self {
        use BusyWhy::*;
        [None, MachineRestarted, AccountOut, AccountAsked, KeptGone, CodexUpdate, Idle, HelperAsked, AccountMoved]
            .get(v as usize)
            .copied()
            .unwrap_or(None)
    }
}

impl BusyStepKind {
    fn from_u8(v: u8) -> Self {
        use BusyStepKind::*;
        [Label, StartShell, ApplyLaunchArgs, ResumeConversation, NoticeSent, QuitAgent, StartOn, WaitIdle, StartAgent, FirstScreen, HandTask]
            .get(v as usize)
            .copied()
            .unwrap_or(Label)
    }
}

impl BusyEnd {
    fn from_u8(v: u8) -> Self {
        use BusyEnd::*;
        [Done, TimedOut, Failed, Cancelled, OverBound].get(v as usize).copied().unwrap_or(Failed)
    }
}

fn put_text(v: &mut Vec<u8>, text: &str) {
    let mut end = text.len().min(BUSY_MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    v.extend_from_slice(&(end as u16).to_le_bytes());
    v.extend_from_slice(&text.as_bytes()[..end]);
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("pane busy payload: {why}"))
}

/// Reads a payload front to back, refusing anything short or oversized.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>().ok_or_else(|| bad("too short"))?;
        self.0 = rest;
        Ok(*head)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn text(&mut self) -> io::Result<String> {
        let len = u16::from_le_bytes(self.take::<2>()?) as usize;
        if len > BUSY_MAX_TEXT {
            return Err(bad("text over its cap"));
        }
        let bytes = self.0.get(..len).ok_or_else(|| bad("shorter than its text"))?;
        self.0 = &self.0[len..];
        String::from_utf8(bytes.to_vec()).map_err(|_| bad("not utf-8"))
    }
}

/// `sid u64, verb u8, why u8, current u8, n u8, started_ms u64,
/// bound_ms u32`, then the texts `why_a, why_b, agent, model, dir`
/// (`len u16` + utf-8 each), then `n` steps of `kind u8` + text.
/// Bytes after that are a later build's additions.
pub fn encode_pane_busy(sid: u64, b: &PaneBusy) -> Vec<u8> {
    let steps = &b.steps[..b.steps.len().min(BUSY_MAX_STEPS)];
    let mut v = Vec::with_capacity(64);
    v.extend_from_slice(&sid.to_le_bytes());
    v.extend_from_slice(&[b.verb as u8, b.why as u8, b.current, steps.len() as u8]);
    v.extend_from_slice(&b.started_ms.to_le_bytes());
    v.extend_from_slice(&b.bound_ms.to_le_bytes());
    for t in [&b.why_a, &b.why_b, &b.agent, &b.model, &b.dir] {
        put_text(&mut v, t);
    }
    for s in steps {
        v.push(s.kind as u8);
        put_text(&mut v, &s.arg);
    }
    v
}

pub fn decode_pane_busy(payload: &[u8]) -> io::Result<(u64, PaneBusy)> {
    let mut r = Reader(payload);
    let sid = u64::from_le_bytes(r.take::<8>()?);
    let [verb, why, current, n] = r.take::<4>()?;
    if n as usize > BUSY_MAX_STEPS {
        return Err(bad("too many steps"));
    }
    let started_ms = u64::from_le_bytes(r.take::<8>()?);
    let bound_ms = u32::from_le_bytes(r.take::<4>()?);
    let (why_a, why_b, agent, model, dir) = (r.text()?, r.text()?, r.text()?, r.text()?, r.text()?);
    let mut steps = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let kind = BusyStepKind::from_u8(r.u8()?);
        steps.push(BusyStep { kind, arg: r.text()? });
    }
    let busy = PaneBusy {
        verb: BusyVerb::from_u8(verb),
        why: BusyWhy::from_u8(why),
        why_a,
        why_b,
        agent,
        model,
        dir,
        steps,
        current: current.min(n),
        started_ms,
        bound_ms,
    };
    Ok((sid, busy))
}

/// `sid u64, end u8, step u8, detail` (`len u16` + utf-8).
pub fn encode_pane_free(sid: u64, f: &PaneFree) -> Vec<u8> {
    let mut v = Vec::with_capacity(12 + f.detail.len().min(BUSY_MAX_TEXT));
    v.extend_from_slice(&sid.to_le_bytes());
    v.extend_from_slice(&[f.end as u8, f.step]);
    put_text(&mut v, &f.detail);
    v
}

pub fn decode_pane_free(payload: &[u8]) -> io::Result<(u64, PaneFree)> {
    let mut r = Reader(payload);
    let sid = u64::from_le_bytes(r.take::<8>()?);
    let [end, step] = r.take::<2>()?;
    Ok((sid, PaneFree { end: BusyEnd::from_u8(end), step, detail: r.text()? }))
}

#[cfg(test)]
#[path = "pane_busy_tests.rs"]
mod tests;
