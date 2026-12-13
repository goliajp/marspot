//! Whether a codex pane the shared allocation would move may be switched
//! now, as one line that reads back to the same answer.
//!
//! A pane may go when the badge menu's own switch would take it: no
//! switch of it under way and none begun within the cool-down, no move
//! the credits rule has already told the session of, a command
//! line the resume can stand in for, a thread peerbus knows, the two
//! homes sharing one `thread-writer-locks` directory (otherwise both
//! daemons could load the thread at once), and peerbus finding the
//! session idle with no sub-agent at work and no mail queued in the old
//! home.  The local checks come first; peerbus is asked only when they
//! pass.
//!
//! The line is `key=value` words: `to=P<n> why=<word> mode=<dryrun|live>
//! thread= argv= switching= cool_down= told= locks=` (each `0` or `1`),
//! `held=` (`-` when peerbus let it go, `?` when it was not asked, else
//! its reason) and `decision=` (`switch`, `held:<reason>`, or
//! `failed:<reason>` for a live switch that went and then did not happen,
//! which reads back as the switch it tried).

use std::path::Path;

/// One move the allocation would make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Want {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub why: &'static str,
    pub refused_at: Option<i64>,
}

/// What peerbus said of the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Peer {
    /// Not asked: a local check refused first.
    Unasked,
    Free,
    Held(&'static str),
}

/// Everything the answer reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Checks {
    pub thread: bool,
    pub argv: bool,
    pub switching: bool,
    pub cool_down: bool,
    /// The credits rule told the session it moves within the minute.
    pub told: bool,
    pub locks: bool,
    pub peer: Peer,
}

/// What peerbus may answer, as `switch::held_word` words it.
#[cfg(test)]
const HELD: [&str; 6] = ["busy", "sub_agent", "queued", "switching", "not_bound", "state_unknown"];

/// The local checks' reason not to switch, if there is one.
pub(super) fn local(c: &Checks) -> Option<&'static str> {
    if c.switching {
        Some("switching")
    } else if c.cool_down {
        Some("cool_down")
    } else if c.told {
        Some("stop_paying_told")
    } else if !c.argv {
        Some("custom_command")
    } else if !c.thread {
        Some("thread_unknown")
    } else if !c.locks {
        Some("locks_not_shared")
    } else {
        None
    }
}

/// `Ok` to switch, else why not; `None` while peerbus is still to be asked.
pub(super) fn decide(c: &Checks) -> Option<Result<(), &'static str>> {
    if let Some(why) = local(c) {
        return Some(Err(why));
    }
    match c.peer {
        Peer::Unasked => None,
        Peer::Free => Some(Ok(())),
        Peer::Held(h) => Some(Err(h)),
    }
}

fn decision_word(d: Result<(), &'static str>) -> String {
    match d {
        Ok(()) => "switch".to_string(),
        Err(why) => format!("held:{why}"),
    }
}

fn bit(b: bool) -> u8 {
    u8::from(b)
}

/// The line for want `w` decided `d` from `c`.
pub(super) fn record(w: &Want, mode: &str, c: &Checks, d: Result<(), &'static str>) -> String {
    line(w, mode, c, &decision_word(d))
}

/// The line for want `w`'s live switch, let go from `c`, that failed for `why`.
pub(super) fn record_failed(w: &Want, c: &Checks, why: &str) -> String {
    line(w, "live", c, &format!("failed:{why}"))
}

fn line(w: &Want, mode: &str, c: &Checks, decision: &str) -> String {
    let held = match c.peer {
        Peer::Unasked => "?",
        Peer::Free => "-",
        Peer::Held(h) => h,
    };
    format!(
        "to=P{} why={} mode={mode} thread={} argv={} switching={} cool_down={} told={} locks={} held={held} decision={}",
        w.to,
        w.why,
        bit(c.thread),
        bit(c.argv),
        bit(c.switching),
        bit(c.cool_down),
        bit(c.told),
        bit(c.locks),
        decision
    )
}

/// The decision written in `line` and the one its checks give again (the
/// shell only writes the lines; reading them back is for their tests);
/// `None` when the line is not one of these.
#[cfg(test)]
pub(super) fn replay(line: &str) -> Option<(String, String)> {
    let word = |k: &str| line.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
    let flag = |k: &str| match word(k)? {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    };
    let peer = match word("held")? {
        "?" => Peer::Unasked,
        "-" => Peer::Free,
        h => Peer::Held(HELD.into_iter().find(|x| *x == h)?),
    };
    let c = Checks {
        thread: flag("thread")?,
        argv: flag("argv")?,
        switching: flag("switching")?,
        cool_down: flag("cool_down")?,
        told: flag("told")?,
        locks: flag("locks")?,
        peer,
    };
    let written = word("decision")?;
    let written = if written.starts_with("failed:") { "switch" } else { written };
    Some((written.to_string(), decision_word(decide(&c)?)))
}

/// Both homes keep their thread locks in one directory: the same one
/// once links are followed, and not each its own.
pub(super) fn locks_shared(from: &Path, to: &Path) -> bool {
    let dir = |h: &Path| std::fs::canonicalize(h.join("thread-writer-locks")).ok();
    from != to && dir(from).is_some_and(|a| dir(to).is_some_and(|b| a == b))
}

#[cfg(test)]
#[path = "auto_switch_tests.rs"]
mod tests;
