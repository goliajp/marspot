//! Keeping a kimi pane's permission mode on the starts marspot makes:
//! which accounts a pane can move to without a wider mode, and the
//! cold restore and the kept pane's start, which are kept the way a
//! move is (`mode.rs`) or not made.

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use marspot_proc::ProcId;

use super::mode::{self, Ask, Recorded};
use super::pane::{with_carry, Carry};
use super::PaneKimi;
use crate::plugins::claudecode::quota::Room;
use crate::plugins::{handoff, pty_op, LogLevel, PluginHost};

/// Why a pane is not moved to an account it could otherwise go to.
pub(super) const HOLD: &str = "the pane's mode cannot be kept there";

/// What identifies a file as read: none when it is missing or cannot
/// be looked at.
type Stamp = Option<(i64, i64, u64, u64)>;

fn stamp(file: &Path) -> Stamp {
    std::fs::metadata(file).ok().map(|m| (m.mtime(), m.mtime_nsec(), m.len(), m.ino()))
}

/// A pane's own record as last read.
struct Source {
    proc: ProcId,
    session: Option<String>,
    wire: Option<PathBuf>,
    record: Stamp,
    read: Result<Recorded, String>,
}

/// The session a move of a pane to an account would resume and its
/// record, as found from the pane's handoff ledger and the home's
/// `session_index.jsonl` when they were as stamped.
#[derive(Clone, PartialEq)]
struct Resolved {
    ledger: Stamp,
    index: Stamp,
    resume: Option<String>,
    wire: Option<PathBuf>,
}

/// What decides the mode a kimi moved to an account starts in: the
/// session the move would resume and that session's record, and the
/// home's `config.toml`.
#[derive(Clone, PartialEq)]
struct Target {
    resolved: Resolved,
    config: Stamp,
    record: Stamp,
}

/// What a kimi moved to an account would start in, as last read.
struct There {
    target: Target,
    ask: Option<Ask>,
}

struct Memo {
    proc: ProcId,
    session: Option<String>,
    record: Stamp,
    target: Target,
    verdict: Result<(), String>,
}

/// A pane's mode as one pass weighs it on every account.
struct Weighed {
    record: Stamp,
    read: Result<Recorded, String>,
}

/// Whether each pane's mode can be kept on each account, remembered
/// until the pane's kimi, its session or its record, or the account's
/// `config.toml`, the session a move there would resume or that
/// session's record, changes.  A record is read whole, so it is read
/// again only once its file changed; the session a move would resume is
/// looked up again only once the ledger or the session index changed,
/// so a remembered answer costs a few stats.
#[derive(Default)]
pub(super) struct Keeps {
    sources: HashMap<u64, Source>,
    there: HashMap<(u64, u8), There>,
    memo: HashMap<(u64, u8), Memo>,
    /// How many times the session a move would resume was looked up.
    #[cfg(test)]
    pub(super) resolutions: u32,
}

impl Keeps {
    /// `rooms` without the accounts of `targets` pane `sid` (on account
    /// `current`) would start on in a mode asking less than it is in,
    /// and those accounts: a move there is not made, so it is not
    /// weighed, counted down or counted.
    pub(super) fn keepable(&mut self, host: &dyn PluginHost, (sid, pane, current): (u64, &PaneKimi, u8), rooms: Vec<(u8, Room)>, targets: &[(u8, PathBuf)]) -> (Vec<(u8, Room)>, Vec<u8>) {
        let mut dropped = Vec::new();
        let source = self.weigh(sid, pane);
        let rooms = rooms
            .into_iter()
            .filter(|(n, _)| {
                let Some((_, home)) = targets.iter().find(|(t, _)| t == n).filter(|_| *n != current) else { return true };
                let kept = self.check(host, sid, pane, &source, (*n, home)).is_ok();
                if !kept {
                    dropped.push(*n);
                }
                kept
            })
            .collect();
        (rooms, dropped)
    }

    /// The mode of the session pane `sid`'s kimi runs, from the record
    /// as last read.
    pub(super) fn mode_of(&mut self, sid: u64, pane: &PaneKimi) -> Result<Recorded, String> {
        self.weigh(sid, pane).read
    }

    /// Pane `sid`'s mode, its record read only when the file changed.
    fn weigh(&mut self, sid: u64, pane: &PaneKimi) -> Weighed {
        let same = |s: &&Source| s.proc == pane.proc && s.session == pane.session;
        // a record not found yet is looked for again
        let wire = match self.sources.get(&sid).filter(same).and_then(|s| s.wire.clone()) {
            Some(w) => Some(w),
            None => pane.session.as_deref().and_then(|id| super::session::wire_of(&pane.home, id)),
        };
        let record = wire.as_deref().and_then(stamp);
        if let Some(s) = self.sources.get(&sid).filter(same).filter(|s| s.record == record) {
            return Weighed { record, read: s.read.clone() };
        }
        let read = wire.as_deref().and_then(mode::recorded).ok_or_else(unreadable);
        self.sources.insert(sid, Source { proc: pane.proc, session: pane.session.clone(), wire, record, read: read.clone() });
        Weighed { record, read }
    }

    /// Err(why) when pane `sid`'s kimi, in the mode `source` holds,
    /// would start on account `to`, under `to_home`, in a mode asking
    /// less.  Said in the log once per answer.
    fn check(&mut self, host: &dyn PluginHost, sid: u64, pane: &PaneKimi, source: &Weighed, (to, to_home): (u8, &Path)) -> Result<(), String> {
        let target = self.target(sid, (to, to_home));
        let fresh = |m: &&Memo| m.proc == pane.proc && m.session == pane.session && m.record == source.record && m.target == target;
        if let Some(m) = self.memo.get(&(sid, to)).filter(fresh) {
            return m.verdict.clone();
        }
        let verdict = match &source.read {
            Ok(s) => mode::flags(*s, self.there(sid, (to, to_home), &target)).map(|_| ()),
            Err(why) => Err(why.clone()),
        };
        if let Err(why) = &verdict {
            host.log(LogLevel::Info, "quota.mode_kept", &format!("sid={sid}: not moved to profile {to}: {why}"));
        }
        self.memo.insert((sid, to), Memo { proc: pane.proc, session: pane.session.clone(), record: source.record, target, verdict: verdict.clone() });
        verdict
    }

    /// What a kimi pane `sid` moved to `to` would start in, read again
    /// only when `target` changed.
    fn there(&mut self, sid: u64, (to, home): (u8, &Path), target: &Target) -> Option<Ask> {
        if let Some(t) = self.there.get(&(sid, to)).filter(|t| t.target == *target) {
            return t.ask;
        }
        let ask = mode::there(home, target.resolved.resume.as_deref());
        self.there.insert((sid, to), There { target: target.clone(), ask });
        ask
    }

    /// What a move of pane `sid` to account `to`, the kimi home `home`,
    /// would start from, as it stands now.  The session it resumes is
    /// taken from the last answer while the ledger and the session index
    /// are as they were and that session's record is still there.
    fn target(&mut self, sid: u64, (to, home): (u8, &Path)) -> Target {
        let ledger = stamp(&handoff::kimi_resume_ledger(sid));
        let index = stamp(&home.join("session_index.jsonl"));
        let config = stamp(&home.join("config.toml"));
        let known = self.memo.get(&(sid, to)).map(|m| &m.target.resolved).filter(|r| r.ledger == ledger && r.index == index);
        if let Some(r) = known {
            let record = r.wire.as_deref().and_then(stamp);
            // a record gone since means the session is no longer resumed
            if r.wire.is_none() || record.is_some() {
                return Target { resolved: r.clone(), config, record };
            }
        }
        #[cfg(test)]
        {
            self.resolutions += 1;
        }
        let resume = handoff::kimi_resume(sid, home);
        let wire = resume.as_deref().and_then(|id| super::session::wire_of(home, id));
        let record = wire.as_deref().and_then(stamp);
        Target { resolved: Resolved { ledger, index, resume, wire }, config, record }
    }

    /// Weigh pane `sid` afresh on its next pass: a move these answers
    /// let through was not made.
    pub(super) fn forget(&mut self, sid: u64) {
        self.sources.remove(&sid);
        self.there.retain(|(s, _), _| *s != sid);
        self.memo.retain(|(s, _), _| *s != sid);
    }

    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.sources.retain(|sid, _| live(*sid));
        self.there.retain(|(sid, _), _| live(*sid));
        self.memo.retain(|(sid, _), _| live(*sid));
    }
}

fn unreadable() -> String {
    "this session's record cannot be read, so its permission mode is not known".to_string()
}

/// What a kimi marspot starts again keeps the mode of.
pub(crate) enum Restart<'a> {
    /// Session `id` under `home`, resumed.
    Session { home: &'a Path, id: &'a str },
    /// The kimi pane `sid` last ran, as its cold-restore row says; a
    /// pane with none, or whose session cannot be read, starts only
    /// where kimi starts in manual, which asks most.
    Pane(u64),
}

/// Run `f` with every kimi it starts kept in the mode `from` names, or
/// started not at all: None and the reason when it cannot be kept.
pub(crate) fn restart<T>(from: Restart, f: impl FnOnce() -> Option<T>) -> Result<T, String> {
    let source = match from {
        Restart::Session { home, id } => super::session::wire_of(home, id)
            .and_then(|w| mode::recorded(&w))
            .ok_or_else(|| "the session's record cannot be read, so its permission mode is not known".to_string())?,
        Restart::Pane(sid) => last_mode(sid).unwrap_or_else(|why| Recorded { unknown: Some(why), ..Recorded::default() }),
    };
    match with_carry(Carry { alias: None, mode: Some(source) }, f) {
        (_, Some(why)) => Err(why),
        (Some(out), None) => Ok(out),
        (None, None) => Err("the line cannot be built".to_string()),
    }
}

/// The mode of the session pane `sid`'s kimi last ran, or why it is
/// not known.
fn last_mode(sid: u64) -> Result<Recorded, &'static str> {
    const NONE: &str = "no earlier kimi session of this pane is known";
    let file = marspot::paths::state_root().join("plugins").join("kimi").join(crate::plugins::cold_resume::FILE);
    let rows = crate::plugins::cold_resume::decode(&std::fs::read_to_string(file).map_err(|_| NONE)?);
    let row = rows.into_iter().find(|r| r.sid == sid).ok_or(NONE)?;
    super::session::wire_of(Path::new(&row.home), &row.session)
        .and_then(|w| mode::recorded(&w))
        .ok_or("the record of this pane's last kimi session cannot be read")
}

/// An op that fails at once with `why`, before anything is stopped or
/// typed, so `card` (its steps left to this) shows the reason over the
/// pane, at the start of `target`.
pub(crate) fn refused_op(name: &'static str, card: pty_op::card::Card, target: &str, why: String) -> pty_op::PtyOp {
    use marspot::shell_proto::BusyStepKind;
    let card = card.step(pty_op::card::CardStep::with(BusyStepKind::StartAgent, target, "keep_mode"));
    let fail: pty_op::CallFn = Arc::new(move || Err(why.clone()));
    pty_op::PtyOp::new(name).card(card).step(pty_op::Step::call(fail).named("keep_mode"))
}

#[cfg(test)]
#[path = "keep_tests.rs"]
mod tests;
